/**
 * P6.15 native public media acceptance. Every operation uses real HTTP and a disposable
 * Phase 6 test stack.
 * No production user media, passwords, tokens, or store keys. Fail if the required fixture
 * users/tenants are absent after the slice is implemented; no success from skipped tests.
 */
import { deflateSync } from 'node:zlib';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { expect, type APIRequestContext } from '@playwright/test';
import { signIn, test, uiPath } from '../support/browser';
import { withCollectionPrefix } from '../../support/wire';
import {
  admin, anonymous, call, errorsOf, isRecord, member, resourceOf, resourcesOf, show, tenantB, until, whileBusy,
  type ApiResult, type Client,
} from '../support/api';
import {
  ATTACHMENTS, collectionName, dropParent, parentRecord, put, sha256Hex, stored, uploadOf,
  type Parent, type Upload,
} from '../support/files';
import { platformAdmin } from '../support/observability';
import { registerSecret } from '../support/run-secrets';
import { forSlice } from '../support/slices';

const MEDIA = '/modules/kn-files/public-media';
const UPLOADS = '/modules/kn-files/public-media-uploads';
const PUBLICATIONS = '/modules/kn-files/public-media-publications';
const POLICIES = 'files.public-media-policies';
const CALLS = 'quota.guest-api-calls-per-day';
const RECORDS = 'quota.guest-records-per-day';

// Unlike the existing sniff-only fixture, this is a complete, decodable 1x1 RGB PNG.
function crc32(bytes: Buffer): number {
  let crc = 0xffffffff;
  for (const byte of bytes) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit += 1) crc = (crc >>> 1) ^ ((crc & 1) ? 0xedb88320 : 0);
  }
  return (crc ^ 0xffffffff) >>> 0;
}
function chunk(kind: string, bytes: Buffer): Buffer {
  const payload = Buffer.concat([Buffer.from(kind), bytes]);
  const length = Buffer.alloc(4);
  length.writeUInt32BE(bytes.length);
  const checksum = Buffer.alloc(4);
  checksum.writeUInt32BE(crc32(payload));
  return Buffer.concat([length, payload, checksum]);
}
const PNG = Buffer.concat([
  Buffer.from('89504e470d0a1a0a', 'hex'),
  chunk('IHDR', Buffer.from('00000001000000010802000000', 'hex')),
  chunk('IDAT', deflateSync(Buffer.from([0, 20, 80, 160]))),
  chunk('IEND', Buffer.alloc(0)),
]);
const PRIVATE_METADATA = 'Synthetic private image metadata';
const PNG_WITH_METADATA = Buffer.concat([
  PNG.subarray(0, 33),
  chunk('tEXt', Buffer.from(`Comment\0${PRIVATE_METADATA}`)),
  PNG.subarray(33),
]);
const HTML = Buffer.from('<html><script>throw new Error("must never run")</script></html>');

interface Policy {
  collectionId: string;
  catalogCollectionId: string;
  catalogReferenceFieldId: string;
  guestReadEnabled: boolean;
  guestIntakeEnabled: boolean;
  publicationMode: 'moderated' | 'automatic';
  allowCaption: boolean;
  allowedTypes: string[];
  maxObjectBytes: number;
  maxPending: number;
  maxDailyAttempts: number;
  maxDailyBytes: number;
  moderationTtlSeconds: number;
}

interface Pending {
  id: string;
  secret: string;
  upload: Upload;
}

interface Fixture {
  catalog: Parent;
  media: string;
  policy: Policy;
  operatorPath: string;
  grants: string[];
  saved: Map<string, { id: string; value: unknown } | null>;
}

function required(client: Client | null, description: string): Client {
  if (client === null) throw new Error('Required isolated fixture missing: ' + description);
  return client;
}

const operator = () => required(platformAdmin, 'platform admin');
const otherTenant = () => required(tenantB, 'tenant B');
const otherGuest = (): Client => ({ ...otherTenant(), label: 'tenant B guest', token: null });

async function setting(request: APIRequestContext, path: string, key: string) {
  const result = await call(request, operator(), 'GET', `${path}?filter%5Bkey%5D=${encodeURIComponent(key)}`);
  expect(result.status).toBe(200);
  const rows = resourcesOf(result).filter(row => row.attributes.key === key);
  expect(rows.length).toBeLessThanOrEqual(1);
  return rows[0] ? { id: rows[0].id, value: rows[0].attributes.value } : null;
}

async function writeProtected(request: APIRequestContext, f: Fixture, key: string, value: unknown): Promise<void> {
  const current = await setting(request, f.operatorPath, key);
  if (!f.saved.has(key)) f.saved.set(key, current);
  const result = current === null
    ? await call(request, operator(), 'POST', f.operatorPath, { data: { type: 'setting-values', attributes: { key, scope: 'tenant', value } } })
    : await call(request, operator(), 'PATCH', `${f.operatorPath}/${current.id}`, { data: { type: 'setting-values', id: current.id, attributes: { value } } });
  expect([200, 201], show(result)).toContain(result.status);
}

async function policy(request: APIRequestContext, f: Fixture, changes: Partial<Policy>): Promise<void> {
  f.policy = { ...f.policy, ...changes };
  await writeProtected(request, f, POLICIES, [f.policy]);
}

async function objectGrant(request: APIRequestContext, profileId: string, collectionId: string, create: boolean): Promise<string> {
  const response = await whileBusy(() => call(request, admin, 'POST', '/api/profile-object-permissions', {
    data: {
      type: 'profile-object-permissions',
      attributes: { canRead: true, canCreate: create, canEdit: false, canDelete: false },
      relationships: {
        profileId: { data: { type: 'profiles', id: profileId } },
        collectionId: { data: { type: 'collections', id: collectionId } },
      },
    },
  }));
  expect(response.status, show(response)).toBe(201);
  return resourceOf(response).id;
}

async function fixture(request: APIRequestContext): Promise<Fixture> {
  required(member, 'signed member');
  required(tenantB, 'tenant B');
  const tenants = await call(request, admin, 'GET', '/api/tenants');
  expect(tenants.status).toBe(200);
  expect(resourcesOf(tenants)).toHaveLength(1);
  const operatorPath = `/api/admin/tenants/${resourcesOf(tenants)[0].id}/setting-values`;
  const existing = await setting(request, operatorPath, POLICIES);
  // Never overwrite a real media policy or a different test's policy. The dedicated gate
  // fixture must start with no enabled public-media policy.
  expect(existing?.value ?? []).toEqual([]);

  const catalog = await parentRecord(request);
  const media = collectionName();
  const definition = await withCollectionPrefix(media, idPrefix => call(request, admin, 'POST', '/api/collection-definitions', {
    data: { type: 'collection-definitions', attributes: {
      name: media, displayName: media, idPrefix, fields: [
        { name: 'catalog', displayName: 'Catalog', type: 'LOOKUP', reference: { collection: catalog.collection } },
      ],
    } },
  }));
  expect([200, 201]).toContain(definition.status);
  const collections = await call(request, admin, 'GET', `/api/collections?filter[name][eq]=${media}`);
  expect(collections.status).toBe(200);
  expect(resourcesOf(collections)).toHaveLength(1);
  const collectionId = resourcesOf(collections)[0].id;
  const fields = await call(request, admin, 'GET', `/api/fields?filter[collectionId][eq]=${encodeURIComponent(collectionId)}&filter[name][eq]=catalog`);
  expect(fields.status).toBe(200);
  expect(resourcesOf(fields)).toHaveLength(1);
  const f: Fixture = {
    catalog, media, operatorPath, grants: [], saved: new Map(),
    policy: {
      collectionId, catalogCollectionId: catalog.collectionId, catalogReferenceFieldId: resourcesOf(fields)[0].id,
      guestReadEnabled: false, guestIntakeEnabled: false, publicationMode: 'moderated',
      allowCaption: false, allowedTypes: ['image/png', 'image/jpeg'],
      maxObjectBytes: 4096, maxPending: 4, maxDailyAttempts: 20, maxDailyBytes: 65536, moderationTtlSeconds: 300,
    },
  };

  try {
    await writeProtected(request, f, CALLS, 100_000);
    await writeProtected(request, f, RECORDS, 100_000);
    const profiles = await call(request, admin, 'GET', '/api/profiles?filter[name][eq]=Guest');
    expect(profiles.status).toBe(200);
    expect(resourcesOf(profiles)).toHaveLength(1);
    const guestId = resourcesOf(profiles)[0].id;
    f.grants.push(await objectGrant(request, guestId, catalog.collectionId, false));
    f.grants.push(await objectGrant(request, guestId, collectionId, true));
    const ready = await until(() => call(request, anonymous, 'GET', `/api/${media}?page[size]=1`), r => r.status === 200, 30_000);
    expect(ready.status, show(ready)).toBe(200);
    const readableCatalog = await until(() => call(request, anonymous, 'GET', `/api/${catalog.collection}/${catalog.record}`), r => r.status === 200, 30_000);
    expect(readableCatalog.status, show(readableCatalog)).toBe(200);
    await policy(request, f, {});
    return f;
  } catch (error) {
    await cleanup(request, f);
    throw error;
  }
}

async function cleanup(request: APIRequestContext, f: Fixture): Promise<void> {
  if (await setting(request, f.operatorPath, POLICIES) !== null) {
    await policy(request, f, { guestIntakeEnabled: false, guestReadEnabled: false });
  }
  for (const [key, saved] of [...f.saved].reverse()) {
    const current = await setting(request, f.operatorPath, key);
    if (saved === null && current !== null) {
      const removed = await call(request, operator(), 'DELETE', `${f.operatorPath}/${current.id}`);
      expect(removed.status).toBe(204);
    } else if (saved !== null) {
      await writeProtected(request, f, key, saved.value);
    }
  }
  for (const id of f.grants) await call(request, admin, 'DELETE', `/api/profile-object-permissions/${id}`);
  await call(request, admin, 'DELETE', `/api/collections/${f.policy.collectionId}?confirmDestructive=true`);
  await dropParent(request, f.catalog);
}

function intake(request: APIRequestContext, f: Fixture, bytes: Buffer = PNG,
  attributes: Record<string, unknown> = {}, client: Client = anonymous): Promise<ApiResult> {
  return call(request, client, 'POST', UPLOADS, {
    data: { type: 'public-media-uploads', attributes: {
      collection: f.media, catalogKey: f.catalog.record, name: 'fixture.png',
      contentType: 'image/png', size: bytes.length, sha256: sha256Hex(bytes), ...attributes,
    } },
  });
}

function pending(response: ApiResult): Pending {
  // Register secrets before any assertion could render a response. Do not use show() here.
  const data = response.body.data;
  const meta = isRecord(data) && isRecord(data.meta) ? data.meta : {};
  const secret = typeof meta.completionSecret === 'string' ? registerSecret(meta.completionSecret) : '';
  expect(response.status).toBe(201);
  const upload = uploadOf(response);
  expect(secret.length).toBe(43);
  const row = resourceOf(response);
  expect(row.attributes.status).toBe('PENDING');
  expect(row.attributes).not.toHaveProperty('publicId');
  expect(row.attributes).not.toHaveProperty('record');
  return { id: row.id, upload, secret };
}

function complete(request: APIRequestContext, p: Pending, client: Client = anonymous, secret = p.secret): Promise<ApiResult> {
  return call(request, client, 'POST', `${UPLOADS}/${encodeURIComponent(p.id)}/completions`, {
    data: { type: 'public-media-completions', attributes: { completionSecret: secret } },
  });
}

function list(request: APIRequestContext, f: Fixture, client = anonymous): Promise<ApiResult> {
  return call(request, client, 'GET', `${MEDIA}?collection=${encodeURIComponent(f.media)}&catalogKey=${encodeURIComponent(f.catalog.record)}`);
}

async function mediaCount(request: APIRequestContext, f: Fixture): Promise<number> {
  const result = await call(request, admin, 'GET', `/api/${f.media}?page[size]=100`);
  expect(result.status).toBe(200);
  return resourcesOf(result).length;
}

function published(response: ApiResult): string {
  expect(response.status).toBe(200);
  const row = resourceOf(response);
  expect(row.attributes.status).toBe('PUBLISHED');
  expect(typeof row.attributes.publicId).toBe('string');
  for (const name of ['attachmentId', 'record', 'owner', 'sha256', 'key', 'filename', 'completionSecret']) {
    expect(row.attributes).not.toHaveProperty(name);
  }
  return String(row.attributes.publicId);
}

function content(request: APIRequestContext, id: string, client = anonymous) {
  return request.get(`${client.base}${MEDIA}/${encodeURIComponent(id)}/content`, {
    failOnStatusCode: false, maxRedirects: 0,
  });
}

/** Only an explicit, documented edge pre-admission refusal may retry. A forwarded module failure,
 * transport failure or any completed admission remains the case's actual result. */
async function afterGuestConvergence(send: () => Promise<ApiResult>): Promise<ApiResult> {
  return until(send, response => {
    const errors = errorsOf(response);
    return !(response.status === 503 && response.headers['retry-after'] === '1' && errors.length === 1
      && ['SERVICE_UNAVAILABLE', 'RATE_LIMIT_UNAVAILABLE'].includes(errors[0].code ?? ''));
  }, 30_000);
}

/** Admit an upload after the explicit edge pre-admission convergence refusal, retaining the strict
 * 201 and capability checks in pending(). A public read becoming ready does not certify intake. */
async function admittedIntake(request: APIRequestContext, f: Fixture, bytes: Buffer = PNG,
  attributes: Record<string, unknown> = {}, client: Client = anonymous): Promise<Pending> {
  return pending(await afterGuestConvergence(() => intake(request, f, bytes, attributes, client)));
}

async function expectRefusedAfterConvergence(send: () => Promise<ApiResult>): Promise<void> {
  const settled = await afterGuestConvergence(async () => {
    const response = await send();
    if (response.status === 201) {
      pending(response); // register any unexpectedly issued capability before failing
      throw new Error('Closed public media admitted an upload');
    }
    return response;
  });
  expect(settled.status, `closed media response: ${settled.status}, ${errorsOf(settled).map(error => error.code).join(', ')}`).toBe(404);
}

async function readyForPublicRead(request: APIRequestContext, f: Fixture): Promise<void> {
  const ready = await until(() => list(request, f), r => r.status === 200, 30_000);
  expect(ready.status).toBe(200);
}

async function automatic(request: APIRequestContext, f: Fixture): Promise<string> {
  await policy(request, f, { publicationMode: 'automatic' });
  await policy(request, f, { guestReadEnabled: true, guestIntakeEnabled: true });
  await readyForPublicRead(request, f);
  const p = await admittedIntake(request, f);
  expect(await put(request, p.upload, PNG)).toBe(200);
  return published(await complete(request, p));
}

// The platform-modules runner has one worker. Each case owns and restores its fixture,
// so a failure must preserve the remaining independent case results.

test.describe('P6.15 public media', forSlice('p6/15'), () => {
  test('R7 defaults closed, even with ordinary Guest read and create grants', async ({ request }) => {
    const f = await fixture(request);
    try {
      await expectRefusedAfterConvergence(() => intake(request, f));
      await expectRefusedAfterConvergence(() => list(request, f));
      expect(await mediaCount(request, f)).toBe(0);
      await policy(request, f, { guestReadEnabled: true });
      await expectRefusedAfterConvergence(() => intake(request, f));
      const visible = await until(() => list(request, f), r => r.status === 200, 30_000);
      expect(resourcesOf(visible)).toHaveLength(0);
    } finally {
      await cleanup(request, f);
    }
  });

  test('R8/R9/R10 exact guest intake, scoped capability, verified PNG and safe replay', async ({ request, page }) => {
    const f = await fixture(request);
    try {
      await policy(request, f, { publicationMode: 'automatic' });
      await policy(request, f, { guestReadEnabled: true, guestIntakeEnabled: true });
      await readyForPublicRead(request, f);
      // A valid supplied member credential has no effect on the public route. The record
      // still has guest provenance after finalization with the scoped completion secret.
      const p = await admittedIntake(request, f, PNG_WITH_METADATA, {}, admin);
      expect(await mediaCount(request, f)).toBe(0);
      expect(resourcesOf(await list(request, f))).toHaveLength(0);
      await expectRefusedAfterConvergence(() => complete(request, p, otherGuest()));
      await expectRefusedAfterConvergence(() => complete(request, p, anonymous, 'A'.repeat(43)));
      expect((await complete(request, p)).status).toBe(409); // correct proof; bytes not uploaded
      expect(await put(request, p.upload, PNG_WITH_METADATA)).toBe(200);
      const id = published(await complete(request, p));
      expect(published(await complete(request, p))).toBe(id);
      expect(await mediaCount(request, f)).toBe(1);
      const records = await call(request, admin, 'GET', `/api/${f.media}?page[size]=1`);
      expect(records.status).toBe(200);
      expect(resourcesOf(records)[0].attributes.createdBy ?? null).toBeNull();
      const publicList = await list(request, f);
      expect(publicList.status).toBe(200);
      expect(resourcesOf(publicList).map(row => row.id)).toEqual([id]);
      const image = await content(request, id);
      expect(image.status()).toBe(200);
      expect(image.headers()['content-type']).toBe('image/png');
      const servedBytes = await image.body();
      expect(image.headers()['content-length']).toBe(String(servedBytes.length));
      expect(image.headers()['cache-control']).toContain('no-store');
      expect(image.headers()['x-content-type-options']).toBe('nosniff');
      expect(image.headers()['cross-origin-resource-policy']).toBe('cross-origin');
      expect(image.headers()['set-cookie']).toBeUndefined();
      expect(image.headers()['access-control-allow-credentials']).not.toBe('true');
      expect(servedBytes.subarray(0, 8)).toEqual(PNG.subarray(0, 8));
      // B8: published bytes are the stripped derivative; the browser decodes it below.
      expect(servedBytes.includes(Buffer.from(PRIVATE_METADATA))).toBe(false);
      expect(sha256Hex(servedBytes)).not.toBe(sha256Hex(PNG_WITH_METADATA));
      expect((await content(request, id, otherGuest())).status()).toBe(404);
      expect((await content(request, p.id)).status()).toBe(404);
      // The browser visits a real separate loopback HTTP origin. The embedding page supplies
      // only HTML; its image request goes straight to the tested edge without a credential.
      const imageUrl = `${anonymous.base}${MEDIA}/${encodeURIComponent(id)}/content`;
      const embedding = createServer((_request, response) => {
        response.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
        response.end(`<img id="image" src="${imageUrl}">`);
      });
      embedding.listen(0, '127.0.0.1');
      await once(embedding, 'listening');
      try {
        const address = embedding.address();
        if (address === null || typeof address === 'string') throw new Error('Loopback media fixture has no port');
        const origin = `http://127.0.0.1:${address.port}`;
        expect(new URL(imageUrl).origin).not.toBe(origin);
        await readyForPublicRead(request, f);
        const imageResponse = Promise.race([
          page.waitForResponse(response => response.url() === imageUrl, { timeout: 15_000 }),
          page.waitForEvent('requestfailed', {
            predicate: failed => failed.url() === imageUrl, timeout: 15_000,
          }).then(failed => { throw new Error(`Browser image network failure: ${failed.failure()?.errorText ?? 'unknown'}`); }),
        ]);
        const [rendered] = await Promise.all([imageResponse, page.goto(`${origin}/`, { waitUntil: 'domcontentloaded' })]);
        expect(rendered.status()).toBe(200);
        const imageHeaders = await rendered.request().allHeaders();
        expect(imageHeaders.authorization).toBeUndefined();
        expect(imageHeaders.cookie).toBeUndefined();
        await expect.poll(() => page.locator('#image').evaluate((element: HTMLImageElement) => element.naturalWidth)).toBe(1);
      } finally {
        embedding.closeAllConnections();
        await new Promise<void>((resolve, reject) => embedding.close(error => error ? reject(error) : resolve()));
      }
    } finally {
      await cleanup(request, f);
    }
  });

  test('R7 ordinary Guest record create cannot create a public image link', async ({ request }) => {
    const f = await fixture(request);
    try {
      await policy(request, f, { guestReadEnabled: true });
      await readyForPublicRead(request, f);
      const made = await call(request, anonymous, 'POST', `/api/${f.media}`, {
        data: { type: f.media, attributes: {}, relationships: { catalog: { data: { type: f.catalog.collection, id: f.catalog.record } } } },
      });
      expect(made.status, show(made)).toBe(201);
      const id = resourceOf(made).id;
      // The create can invalidate the Edge view. Retry only the explicit pre-admission
      // refusal, and still require a real 404 with redirects disabled.
      const denied = await afterGuestConvergence(async () => {
        const response = await content(request, id);
        const status = response.status();
        const headers = response.headers();
        const body: unknown = status === 503 && headers['retry-after'] === '1' ? await response.json() : {};
        return { status, headers, body: isRecord(body) ? body : {} };
      });
      expect(denied.status).toBe(404);
      expect(resourcesOf(await afterGuestConvergence(() => list(request, f)))).toHaveLength(0);
      const forged = await afterGuestConvergence(() => call(request, anonymous, 'POST', PUBLICATIONS, {
        data: { type: 'public-media-publications', attributes: { collection: f.media, record: id, attachmentId: id } },
      }));
      expect(forged.status).toBe(401);
    } finally {
      await cleanup(request, f);
    }
  });

  test('R7/R8 rejects caller spoofing, foreign and unknown catalog key, unknown input', async ({ request }) => {
    const f = await fixture(request);
    try {
      await policy(request, f, { guestReadEnabled: true, guestIntakeEnabled: true });
      await readyForPublicRead(request, f);
      const other = await parentRecord(request, otherTenant());
      try {
        expect((await intake(request, f, PNG, { catalogKey: other.record })).status).toBe(404);
        expect((await intake(request, f, PNG, { collection: other.collection })).status).toBe(404);
        const bad = await intake(request, f, PNG, { tenant: other.collectionId, userId: other.record });
        expect(bad.status).toBe(400);
        expect((await intake(request, f, PNG, { caption: '<script>not public</script>' })).status).toBe(400);
        expect(await mediaCount(request, f)).toBe(0);
      } finally {
        await call(request, otherTenant(), 'DELETE', `/api/collections/${other.collectionId}?confirmDestructive=true`);
      }
    } finally {
      await cleanup(request, f);
    }
  });

  test('R9 invalid passive type, exact declared MIME and immutable PUT cannot publish', async ({ request }) => {
    const f = await fixture(request);
    try {
      await policy(request, f, { publicationMode: 'automatic' });
      await policy(request, f, { guestReadEnabled: true, guestIntakeEnabled: true });
      await readyForPublicRead(request, f);
      const p = await admittedIntake(request, f, HTML);
      expect(await put(request, p.upload, HTML)).toBe(200);
      expect((await complete(request, p)).status).toBeGreaterThanOrEqual(400);
      const mismatch = await admittedIntake(request, f, PNG, { contentType: 'image/jpeg' });
      expect(await put(request, mismatch.upload, PNG)).toBe(200);
      expect((await complete(request, mismatch)).status).toBeGreaterThanOrEqual(400);
      const truncated = await admittedIntake(request, f, PNG.subarray(0, 12));
      expect(await put(request, truncated.upload, PNG.subarray(0, 12))).toBe(200);
      expect((await complete(request, truncated)).status).toBeGreaterThanOrEqual(400);
      const valid = await admittedIntake(request, f);
      expect(await put(request, valid.upload, Buffer.from('wrong-length'))).not.toBe(200);
      const altered = Buffer.from(PNG);
      altered[altered.length - 1] ^= 1;
      expect(await put(request, valid.upload, altered)).not.toBe(200);
      expect(await put(request, valid.upload, PNG)).toBe(200);
      expect(await put(request, valid.upload, PNG)).not.toBe(200); // If-None-Match is signed
      expect(await mediaCount(request, f)).toBe(0);
      expect(resourcesOf(await list(request, f))).toHaveLength(0);
      published(await complete(request, valid));
      expect(await mediaCount(request, f)).toBe(1);
    } finally {
      await cleanup(request, f);
    }
  });

  test('R9/R11 moderator publication and immediate no-data revocation', async ({ request }) => {
    const f = await fixture(request);
    try {
      await policy(request, f, { allowCaption: true });
      await policy(request, f, { guestReadEnabled: true, guestIntakeEnabled: true });
      await readyForPublicRead(request, f);
      const p = await admittedIntake(request, f, PNG, { caption: 'Synthetic public caption' });
      expect(await put(request, p.upload, PNG)).toBe(200);
      const awaiting = await complete(request, p);
      expect(awaiting.status).toBe(200);
      expect(resourceOf(awaiting).attributes.status).toBe('AWAITING_APPROVAL');
      expect(resourceOf(awaiting).attributes).not.toHaveProperty('publicId');
      expect(resourceOf(awaiting).attributes).not.toHaveProperty('caption');
      expect(resourcesOf(await list(request, f))).toHaveLength(0);
      expect(await mediaCount(request, f)).toBe(0);
      const approvalPath = `${UPLOADS}/${encodeURIComponent(p.id)}/approvals`;
      const decision = { data: { type: 'public-media-approvals', attributes: { decision: 'approve' } } };
      expect((await call(request, anonymous, 'POST', approvalPath, decision)).status).toBe(401);
      expect((await call(request, required(member, 'ordinary member'), 'POST', approvalPath, decision)).status).toBe(403);
      const id = published(await call(request, admin, 'POST', approvalPath, decision));
      const resources = resourcesOf(await list(request, f));
      expect(resources).toHaveLength(1);
      expect(resources[0].attributes.caption).toBe('Synthetic public caption');
      expect((await content(request, id)).status()).toBe(200);
      const revoked = await call(request, admin, 'DELETE', `${PUBLICATIONS}/${encodeURIComponent(id)}`);
      expect(revoked.status).toBe(204);
      expect((await content(request, id)).status()).not.toBe(200);
      const gone = await until(() => content(request, id), r => r.status() === 404, 30_000);
      expect(gone.status()).toBe(404);
      expect(resourcesOf(await list(request, f))).toHaveLength(0);
      expect((await complete(request, p)).status).toBe(404);
    } finally {
      await cleanup(request, f);
    }
  });

  test('R8 pending and attempt limits are atomic under concurrent intake', async ({ request }) => {
    const f = await fixture(request);
    try {
      await policy(request, f, { maxPending: 1, maxDailyAttempts: 2, maxDailyBytes: PNG.length * 2 });
      await policy(request, f, { guestReadEnabled: true, guestIntakeEnabled: true });
      const ready = await until(() => list(request, f), r => r.status === 200, 30_000);
      expect(ready.status).toBe(200);
      const attempt = async () => {
        const result = await afterGuestConvergence(() => intake(request, f));
        // Register each capability before the other concurrent request can fail.
        return { status: result.status, accepted: result.status === 201 ? pending(result) : null };
      };
      const outcomes = await Promise.all([attempt(), attempt()]);
      const successes = outcomes.flatMap(result => result.accepted === null ? [] : [result.accepted]);
      expect(outcomes.map(r => r.status).sort()).toEqual([201, 429]);
      expect(await mediaCount(request, f)).toBe(0);
      expect(successes).toHaveLength(1);
      const accepted = successes[0];
      expect(await put(request, accepted.upload, PNG)).toBe(200);
      const waiting = await complete(request, accepted);
      expect(resourceOf(waiting).attributes.status).toBe('AWAITING_APPROVAL');
      published(await call(request, admin, 'POST', `${UPLOADS}/${accepted.id}/approvals`, {
        data: { type: 'public-media-approvals', attributes: { decision: 'approve' } },
      }));
      // The pending slot was released but both admitted attempts were charged.
      const limited = await afterGuestConvergence(() => intake(request, f));
      if (limited.status === 201) pending(limited);
      expect(limited.status).toBe(429);
    } finally {
      await cleanup(request, f);
    }
  });

  test('R7/R10/R11 independent intake/read flags and grant revocation close content', async ({ request }) => {
    const f = await fixture(request);
    try {
      const id = await automatic(request, f);
      await policy(request, f, { guestIntakeEnabled: false });
      await expectRefusedAfterConvergence(() => intake(request, f));
      await readyForPublicRead(request, f);
      expect((await content(request, id)).status()).toBe(200);
      // Drop the exact Guest catalog read grant. A closed generation may return 503, but never bytes.
      await call(request, admin, 'DELETE', `/api/profile-object-permissions/${f.grants[0]}`);
      expect((await content(request, id)).status()).not.toBe(200);
      const denied = await until(() => content(request, id), r => r.status() === 404, 30_000);
      expect(denied.status()).toBe(404);
      await policy(request, f, { guestReadEnabled: false });
      expect((await list(request, f)).status).not.toBe(200);
      expect((await until(() => list(request, f), r => r.status === 404, 30_000)).status).toBe(404);
    } finally {
      await cleanup(request, f);
    }
  });

  test('R7/R8 protected policy alone is insufficient when the finite Guest admission closes', async ({ request }) => {
    const f = await fixture(request);
    try {
      await policy(request, f, { guestReadEnabled: true, guestIntakeEnabled: true });
      await readyForPublicRead(request, f);
      await writeProtected(request, f, RECORDS, 0);
      const limited = await until(async () => {
        const response = await intake(request, f);
        if (response.status === 201) {
          pending(response); // ensure any leaked capability is redacted even on failure
          throw new Error('Guest record budget zero admitted an upload');
        }
        return response;
      }, r => r.status === 429, 30_000);
      expect(limited.status).toBe(429);
      await writeProtected(request, f, CALLS, null);
      expect((await list(request, f)).status).not.toBe(200);
      expect((await until(() => list(request, f), r => r.status === 404, 30_000)).status).toBe(404);
      expect(await mediaCount(request, f)).toBe(0);
    } finally {
      await cleanup(request, f);
    }
  });

  test('R7/R11 signed publication explicitly selects an existing STORED attachment and parent deletion revokes it', async ({ request }) => {
    const f = await fixture(request);
    try {
      await policy(request, f, { publicationMode: 'automatic' });
      await policy(request, f, { guestReadEnabled: true });
      await readyForPublicRead(request, f);
      const made = await call(request, admin, 'POST', `/api/${f.media}`, {
        data: { type: f.media, attributes: {}, relationships: { catalog: { data: { type: f.catalog.collection, id: f.catalog.record } } } },
      });
      expect(made.status, show(made)).toBe(201);
      const record = resourceOf(made).id;
      const parent: Parent = { collectionId: f.policy.collectionId, collection: f.media, record, grants: [] };
      const attachment = await stored(request, admin, parent, PNG_WITH_METADATA);
      expect(resourcesOf(await list(request, f))).toHaveLength(0);
      const intent = { data: { type: 'public-media-publications', attributes: {
        collection: f.media, record, attachmentId: attachment,
      } } };
      expect((await call(request, anonymous, 'POST', PUBLICATIONS, intent)).status).toBe(401);
      const denied = await call(request, required(member, 'member without collection grant'), 'POST', PUBLICATIONS, intent);
      expect([403, 404]).toContain(denied.status);
      const id = published(await call(request, admin, 'POST', PUBLICATIONS, intent));
      const derived = await content(request, id);
      expect(derived.status()).toBe(200);
      expect((await derived.body()).includes(Buffer.from(PRIVATE_METADATA))).toBe(false);
      const original = await request.get(`${admin.base}${ATTACHMENTS}/${attachment}/content`, {
        failOnStatusCode: false, headers: { Authorization: `Bearer ${registerSecret(admin.token ?? '')}` },
      });
      expect(original.status()).toBe(200);
      expect(sha256Hex(await original.body())).toBe(sha256Hex(PNG_WITH_METADATA));
      // The attachment id itself never works as the public identifier.
      expect((await content(request, attachment)).status()).toBe(404);
      expect((await call(request, admin, 'DELETE', `/api/${f.media}/${record}`)).status).toBe(204);
      expect((await content(request, id)).status()).not.toBe(200);
      expect((await until(() => content(request, id), r => r.status() === 404, 30_000)).status()).toBe(404);
      expect(resourcesOf(await list(request, f))).toHaveLength(0);
    } finally {
      await cleanup(request, f);
    }
  });

  test('R7/R11 existing signed private attachment remains a private download', async ({ request }) => {
    const f = await fixture(request);
    try {
      const attachment = await stored(request, admin, f.catalog, PNG);
      expect((await content(request, attachment)).status()).toBe(404);
      const privateRead = await request.get(`${anonymous.base}${ATTACHMENTS}/${attachment}/content`, { failOnStatusCode: false });
      expect(privateRead.status()).toBe(401);
      const signedRead = await request.get(`${admin.base}${ATTACHMENTS}/${attachment}/content`, {
        failOnStatusCode: false, headers: { Authorization: `Bearer ${registerSecret(admin.token ?? '')}` },
      });
      expect(signedRead.status()).toBe(200);
      expect(signedRead.headers()['content-type']).toBe('application/octet-stream');
      expect(signedRead.headers()['content-disposition']).toContain('attachment');
    } finally {
      await cleanup(request, f);
    }
  });
  test('R13 (browser) an administrator sees waiting photos with caption, item and origin', async ({ request, page }) => {
    const f = await fixture(request);
    try {
      await policy(request, f, { allowCaption: true, moderationTtlSeconds: 1209600, maxPending: 200 });
      await policy(request, f, { guestReadEnabled: true, guestIntakeEnabled: true });
      await readyForPublicRead(request, f);
      const p = await admittedIntake(request, f, PNG, { caption: 'A visitor photo' });
      expect(await put(request, p.upload, PNG)).toBe(200);
      expect(resourceOf(await complete(request, p)).attributes.status).toBe('AWAITING_APPROVAL');
      await signIn(page);
      await page.goto(uiPath('/m/kn-files/media-review'));
      await expect(page.getByTestId('kn-media-review')).toBeVisible();
      await page.getByTestId('kn-media-review-collection').selectOption(f.media);
      const card = page.getByTestId('kn-media-review-item').filter({ hasText: 'A visitor photo' });
      await expect(card).toHaveCount(1);
      await expect(card.getByTestId('kn-media-review-origin')).toHaveText('Visitor');
      await expect(card.getByText('parent', { exact: true })).toBeVisible();
      await expect(card.getByText('Expires', { exact: true })).toBeVisible();
      await card.scrollIntoViewIfNeeded();
      await expect.poll(() => card.locator('img').evaluate((image: HTMLImageElement) => image.naturalWidth)).toBe(1);
      expect(await card.innerText()).not.toContain('fixture.png');
      expect(await card.locator('img').getAttribute('src')).toMatch(/^data:image\/png;base64,/);
    } finally { await cleanup(request, f); }
  });

  test('R13 (browser) a member cannot open the page or its list', async ({ request, page }) => {
    const f = await fixture(request);
    try {
      await policy(request, f, { guestReadEnabled: true, guestIntakeEnabled: true });
      await readyForPublicRead(request, f);
      const p = await admittedIntake(request, f);
      expect(await put(request, p.upload, PNG)).toBe(200);
      expect(resourceOf(await complete(request, p)).attributes.status).toBe('AWAITING_APPROVAL');
      expect((await call(request, required(member, 'ordinary member'), 'GET', `${UPLOADS}?collection=${f.media}&status=pending`)).status).toBe(403);
      await signIn(page, 'member');
      await page.goto(uiPath('/m/kn-files/media-review'));
      await expect(page.getByTestId('user-menu-button')).toBeVisible();
      await expect(page.getByTestId('kn-media-review')).toHaveCount(0);
    } finally { await cleanup(request, f); }
  });

  test('R14 (browser) approving two of three publishes exactly those and the published tab takes one down', async ({ request, page }) => {
    const f = await fixture(request);
    try {
      await policy(request, f, { allowCaption: true });
      await policy(request, f, { guestReadEnabled: true, guestIntakeEnabled: true });
      await readyForPublicRead(request, f);
      const ids: string[] = [];
      for (const caption of ['First visitor', 'Second visitor', 'Third visitor']) {
        const p = await admittedIntake(request, f, PNG, { caption });
        ids.push(p.id);
        expect(await put(request, p.upload, PNG)).toBe(200);
        expect(resourceOf(await complete(request, p)).attributes.status).toBe('AWAITING_APPROVAL');
      }
      await signIn(page);
      await page.goto(uiPath('/m/kn-files/media-review'));
      await page.getByTestId('kn-media-review-collection').selectOption(f.media);
      const cards = page.getByTestId('kn-media-review-item');
      await expect(cards).toHaveCount(3);
      for (const id of ids.slice(0, 2)) await page.locator(`[data-testid="kn-media-review-item"][data-id="${id}"]`).getByTestId('kn-media-review-select').check();
      await page.getByTestId('kn-media-review-approve-selected').click();
      await expect(cards).toHaveCount(1);
      const gallery = resourcesOf(await list(request, f));
      expect(gallery.map(row => row.attributes.caption).sort()).toEqual(['First visitor', 'Second visitor']);
      const decision = { data: { type: 'public-media-approvals', attributes: { decision: 'reject' } } };
      const repeat = await call(request, admin, 'POST', `${UPLOADS}/${ids[0]}/approvals`, decision);
      expect([403, 404, 409]).toContain(repeat.status);
      expect(resourcesOf(await list(request, f))).toHaveLength(2);
      await cards.first().getByTestId('kn-media-review-reject').click();
      await expect(cards).toHaveCount(0);
      await page.getByTestId('kn-media-review-published').click();
      await expect(cards).toHaveCount(2);
      await cards.filter({ hasText: 'First visitor' }).getByTestId('kn-media-review-revoke').click();
      await expect(cards).toHaveCount(1);
      expect(resourcesOf(await list(request, f)).map(row => row.attributes.caption)).toEqual(['Second visitor']);
    } finally { await cleanup(request, f); }
  });

});
