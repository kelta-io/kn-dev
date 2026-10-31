/**
 * P1.03 — metadata history, diff and revert (metadata contract item 5;
 * spec: kn-dev/specs/p1/03-kernel-metadata.md).
 *
 * Draft for kn-acceptance `metadata-contract/`. Black-box: HTTP only. Status: not yet run.
 * New-stack only: today's Kelta records no history for system collections and has none of
 * these endpoints. With SHOW_TODAY=1 the cases run on today's stack and fail (404s).
 *
 * Covers R31 (no-op update), C13, C14, C15. The record under test is a user collection, that
 * is, a record of the `collections` system collection (kind config).
 *
 * Environment (beyond support.ts):
 *   API_USER_ID   optional. The platform user id behind API_TOKEN; when set, the C13 case
 *                 checks `changedBy` equals it.
 */
import { test, expect } from '@playwright/test';
import {
  RUN_KN_ONLY,
  call,
  createCollection,
  definitionRowId,
  deleteCollection,
  resourceOf,
  resourcesOf,
  tenantA,
  type Resource,
} from './support';

const API_USER_ID = process.env.API_USER_ID ?? '';

test.describe.configure({ mode: 'serial' });

test.describe('P1.03 metadata history', () => {
  test.skip(!RUN_KN_ONLY, 'new-stack only (spec C12–C15)');

  let record: Resource | undefined;
  let deleted = false;

  test.beforeAll(async ({ request }) => {
    record = await createCollection(request, tenantA, { displayName: 'Acc history v1' });
  });

  test.afterAll(async ({ request }) => {
    if (record !== undefined && !deleted) await deleteCollection(request, tenantA, record.id);
  });

  async function rename(request: Parameters<typeof call>[0], displayName: string): Promise<void> {
    const id = (record as Resource).id;
    const result = await call(request, tenantA, 'PATCH', `/api/collections/${id}`, {
      data: { type: 'collections', id, attributes: { displayName } },
    });
    expect(result.status, JSON.stringify(result.body)).toBe(200);
  }

  async function versions(request: Parameters<typeof call>[0]): Promise<Resource[]> {
    const id = (record as Resource).id;
    const result = await call(request, tenantA, 'GET', `/api/collections/${id}/_history`);
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    return resourcesOf(result);
  }

  test('a version names the caller and source API', async ({ request }) => {
    const [first] = await versions(request);
    expect(first.type).toBe('record-versions');
    expect(first.attributes.versionNumber).toBe(1);
    expect(first.attributes.changeType).toBe('CREATED');
    expect(first.attributes.changeSource).toBe('API');
    expect(first.attributes.changedBy).toBeTruthy();
    expect(first.attributes.changedBy).not.toBe('system');
    if (API_USER_ID !== '') {
      expect(first.attributes.changedBy).toBe(API_USER_ID);
    }
  });

  test('history lists versions newest first', async ({ request }) => {
    await rename(request, 'Acc history v2');
    const list = await versions(request);
    expect(list.map((version) => version.attributes.versionNumber)).toEqual([2, 1]);
    expect(list[0].attributes.changeType).toBe('UPDATED');
    expect(list[0].attributes.changedFields).toEqual(['displayName']);
    const snapshot = list[0].attributes.snapshot as Record<string, unknown>;
    expect(snapshot.displayName).toBe('Acc history v2');

    const id = (record as Resource).id;
    const one = await call(request, tenantA, 'GET', `/api/collections/${id}/_history/1`);
    expect(one.status).toBe(200);
    expect((resourceOf(one).attributes.snapshot as Record<string, unknown>).displayName).toBe('Acc history v1');
  });

  test('a no-op update writes no version', async ({ request }) => {
    await rename(request, 'Acc history v2');
    expect(await versions(request)).toHaveLength(2);
  });

  test('diff shows the changed field', async ({ request }) => {
    const id = (record as Resource).id;
    const result = await call(request, tenantA, 'GET', `/api/collections/${id}/_diff?from=1&to=2`);
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    const diff = resourceOf(result);
    expect(diff.type).toBe('metadata-diffs');
    expect(diff.attributes.changes).toEqual([
      { field: 'displayName', from: 'Acc history v1', to: 'Acc history v2' },
    ]);
    const toCurrent = await call(request, tenantA, 'GET', `/api/collections/${id}/_diff?from=2&to=current`);
    expect(toCurrent.status).toBe(200);
    expect(resourceOf(toCurrent).attributes.changes).toEqual([]);
  });

  test('revert restores and writes a new version', async ({ request }) => {
    const id = (record as Resource).id;
    const result = await call(request, tenantA, 'POST', `/api/collections/${id}/_revert`, {
      data: { type: 'metadata-reverts', attributes: { version: 1 } },
    });
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    expect(resourceOf(result).attributes.displayName).toBe('Acc history v1');
    const list = await versions(request);
    expect(list[0].attributes.versionNumber).toBe(3);
    expect(list[0].attributes.changedFields).toEqual(['displayName']);
  });

  test('revert to the current state writes nothing', async ({ request }) => {
    const id = (record as Resource).id;
    const result = await call(request, tenantA, 'POST', `/api/collections/${id}/_revert`, {
      data: { type: 'metadata-reverts', attributes: { version: 3 } },
    });
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    expect(await versions(request)).toHaveLength(3);
  });

  test('record-versions has no system-collection rows', async ({ request }) => {
    const collectionsRow = await definitionRowId(request, tenantA, 'collections');
    const result = await call(
      request,
      tenantA,
      'GET',
      `/api/record-versions?filter[collectionId][eq]=${collectionsRow}`,
    );
    test.skip(result.status === 404, 'record-versions is not served yet (Phase 2)');
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    expect(resourcesOf(result)).toHaveLength(0);
  });

  test('history outlives the record', async ({ request }) => {
    const id = (record as Resource).id;
    await deleteCollection(request, tenantA, id);
    deleted = true;
    const list = await versions(request);
    expect(list[0].attributes.changeType).toBe('DELETED');
    expect(list[0].attributes.changedFields).toEqual([]);
    expect((list[0].attributes.snapshot as Record<string, unknown>).displayName).toBe('Acc history v1');
    const revert = await call(request, tenantA, 'POST', `/api/collections/${id}/_revert`, {
      data: { type: 'metadata-reverts', attributes: { version: 1 } },
    });
    expect(revert.status, 'no undelete in Phase 1 (spec Q12)').toBe(404);
  });
});
