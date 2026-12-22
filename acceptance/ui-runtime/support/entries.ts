/** Kn-dev spec p8/25 fixtures: a collection's `composer`, its records' entries and attachments. */
import { createHash } from 'node:crypto';
import type { APIRequestContext } from '@playwright/test';
import { api, attributes, expect, object, resource, type Json } from './runtime';

export interface Fixture { collection: string; collectionId: string; record: string }

/** What a record of the collection takes: `note`, `task`, `file` (R9). */
export async function enableComposer(request: APIRequestContext, collectionId: string, composer: readonly string[]): Promise<void> {
  const reply = await api(request, 'PATCH', `/api/collections/${collectionId}`,
    { data: { type: 'collections', id: collectionId, attributes: { composer } } }, { timeout: 30_000 });
  expect(reply.status, JSON.stringify(reply.body)).toBe(200);
}

/** One `record-entries` row on the fixture's record, as the composer writes it; answers its id. */
export async function makeEntry(request: APIRequestContext, fixture: Fixture, values: Json, relationships: Json = {}): Promise<string> {
  const data = { type: 'record-entries', attributes: { ...values },
    relationships: { ...relationships, record: { data: { type: fixture.collection, id: fixture.record } } } };
  // A replica still converging on the collection's `composer` answers 409 or 503 and writes nothing.
  const deadline = Date.now() + 15_000;
  let reply = await api(request, 'POST', '/api/record-entries', { data });
  while ([409, 503].includes(reply.status) && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 250));
    reply = await api(request, 'POST', '/api/record-entries', { data });
  }
  expect(reply.status, JSON.stringify(reply.body)).toBe(201);
  return String(resource(reply.body).id);
}

export async function entryRows(request: APIRequestContext, fixture: Fixture): Promise<{ id: string; attributes: Json }[]> {
  const reply = await api(request, 'GET',
    `/api/record-entries?filter[recordCollection]=${fixture.collection}&filter[record]=${fixture.record}&page[size]=50`);
  expect(reply.status, JSON.stringify(reply.body)).toBe(200);
  return (Array.isArray(reply.body.data) ? reply.body.data : []).filter(object)
    .map((row) => ({ id: String(row.id), attributes: object(row.attributes) ? row.attributes : {} }));
}

/** An attachment on the fixture's record through kn-files: create, `PUT` to the presigned link, complete. */
export async function storeFile(request: APIRequestContext, fixture: Fixture, name: string): Promise<void> {
  const bytes = Buffer.from(`acceptance ${name}\n`);
  const created = await api(request, 'POST', '/api/modules/kn-files/attachments', { data: { type: 'attachments', attributes: {
    collection: fixture.collection, record: fixture.record, name, size: bytes.length, declaredType: 'text/plain',
    sha256: createHash('sha256').update(bytes).digest('hex') } } });
  expect(created.status, JSON.stringify(created.body.errors)).toBe(201);
  const meta = resource(created.body).meta;
  const upload = object(meta) && object(meta.upload) ? meta.upload : {};
  const put = await request.fetch(String(upload.url), { method: 'PUT', headers: object(upload.headers) ? upload.headers as Record<string, string> : {},
    data: bytes, failOnStatusCode: false, maxRedirects: 0 });
  expect(put.status(), 'the store takes the file').toBe(200);
  const done = await api(request, 'POST', `/api/modules/kn-files/attachments/${String(resource(created.body).id)}/completions`);
  expect(done.status, JSON.stringify(done.body.errors)).toBe(200);
  expect(attributes(done.body).status).toBe('STORED');
}
