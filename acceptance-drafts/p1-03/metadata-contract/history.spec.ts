/**
 * P1.03 — metadata history, diff and revert (metadata contract item 5;
 * spec: kn-dev/specs/p1/03-kernel-metadata.md, history contract).
 *
 * Draft for kn-acceptance `metadata-contract/`: a Kelta Next suite, run on Kelta Next only.
 * Black-box: HTTP only. Status: not yet run; first runs at the Phase 1 gate. See README.md.
 *
 * Covers R31 (no-op update), C13, C14, C15. The record under test is a user collection, that
 * is, a record of the `collections` kernel collection (kind config), made through the API.
 * The cases run in order on that one record.
 *
 * Environment (beyond support.ts):
 *   API_USER_ID   optional. The platform user id behind API_TOKEN; when set, the C13 case
 *                 checks `changedBy` equals it. Without it, the case checks only that
 *                 `changedBy` is a user id (C27: never a placeholder).
 */
import { test, expect } from '@playwright/test';
import {
  UUID_PATTERN,
  call,
  createUserCollection,
  definitionRow,
  deleteCollection,
  resourceOf,
  resourcesOf,
  tenantA,
  type Resource,
} from '../support';

const API_USER_ID = process.env.API_USER_ID ?? '';

/**
 * A `record-versions` resource's attributes, 1:1 with `record_version` columns (history
 * contract). `collectionId` holds the collection's definition row id, not its name.
 */
const RECORD_VERSION_ATTRIBUTES: readonly string[] = [
  'collectionId', 'recordId', 'versionNumber', 'changeType', 'changeSource', 'changedBy',
  'changedFields', 'snapshot', 'createdAt',
];

test.describe.configure({ mode: 'serial' });

test.describe('P1.03 metadata history (Kelta Next)', () => {
  let recordId: string | undefined;
  let deleted = false;

  test.beforeAll(async ({ request }) => {
    recordId = (await createUserCollection(request, tenantA, [], { displayName: 'Acc history v1' })).id;
  });

  test.afterAll(async ({ request }) => {
    if (recordId !== undefined && !deleted) await deleteCollection(request, tenantA, recordId);
  });

  function id(): string {
    expect(recordId, 'fixture collection').toBeDefined();
    return recordId as string;
  }

  async function rename(request: Parameters<typeof call>[0], displayName: string): Promise<void> {
    const result = await call(request, tenantA, 'PATCH', `/api/collections/${id()}`, {
      data: { type: 'collections', id: id(), attributes: { displayName } },
    });
    expect(result.status, JSON.stringify(result.body)).toBe(200);
  }

  async function versions(request: Parameters<typeof call>[0]): Promise<Resource[]> {
    const result = await call(request, tenantA, 'GET', `/api/collections/${id()}/_history`);
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    return resourcesOf(result);
  }

  test('a version names the caller and source API', async ({ request }) => {
    const [first] = await versions(request);
    expect(first.type).toBe('record-versions');
    expect(Object.keys(first.attributes).sort()).toEqual([...RECORD_VERSION_ATTRIBUTES].sort());
    expect(first.attributes.collectionId).toBe((await definitionRow(request, tenantA, 'collections')).id);
    expect(first.attributes.recordId).toBe(id());
    expect(Number.isNaN(Date.parse(String(first.attributes.createdAt)))).toBe(false);
    expect(first.attributes.versionNumber).toBe(1);
    expect(first.attributes.changeType).toBe('CREATED');
    expect(first.attributes.changeSource).toBe('API');
    expect(String(first.attributes.changedBy)).toMatch(UUID_PATTERN);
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

    const one = await call(request, tenantA, 'GET', `/api/collections/${id()}/_history/1`);
    expect(one.status, JSON.stringify(one.body)).toBe(200);
    expect((resourceOf(one).attributes.snapshot as Record<string, unknown>).displayName).toBe('Acc history v1');
  });

  test('a no-op update writes no version', async ({ request }) => {
    await rename(request, 'Acc history v2');
    expect(await versions(request)).toHaveLength(2);
  });

  test('diff shows the changed field', async ({ request }) => {
    const result = await call(request, tenantA, 'GET', `/api/collections/${id()}/_diff?from=1&to=2`);
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    const diff = resourceOf(result);
    expect(diff.type).toBe('metadata-diffs');
    expect(diff.attributes.changes).toEqual([
      { field: 'displayName', from: 'Acc history v1', to: 'Acc history v2' },
    ]);
    const toCurrent = await call(request, tenantA, 'GET', `/api/collections/${id()}/_diff?from=2&to=current`);
    expect(toCurrent.status, JSON.stringify(toCurrent.body)).toBe(200);
    expect(resourceOf(toCurrent).attributes.changes).toEqual([]);
  });

  test('revert restores and writes a new version', async ({ request }) => {
    const result = await call(request, tenantA, 'POST', `/api/collections/${id()}/_revert`, {
      data: { type: 'metadata-reverts', attributes: { version: 1 } },
    });
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    expect(resourceOf(result).attributes.displayName).toBe('Acc history v1');
    const list = await versions(request);
    expect(list[0].attributes.versionNumber).toBe(3);
    expect(list[0].attributes.changeSource).toBe('API');
    expect(list[0].attributes.changedFields).toEqual(['displayName']);
  });

  test('revert to the current state writes nothing', async ({ request }) => {
    const result = await call(request, tenantA, 'POST', `/api/collections/${id()}/_revert`, {
      data: { type: 'metadata-reverts', attributes: { version: 3 } },
    });
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    expect(await versions(request)).toHaveLength(3);
  });

  test('record-versions has no system-collection rows', async ({ request }) => {
    const collectionsRow = await definitionRow(request, tenantA, 'collections');
    const result = await call(
      request,
      tenantA,
      'GET',
      `/api/record-versions?filter[collectionId][eq]=${collectionsRow.id}`,
    );
    test.skip(result.status === 404, 'record-versions is not served yet (row core.audit.record-versions, Phase 2)');
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    expect(resourcesOf(result)).toHaveLength(0);
  });

  test('history outlives the record', async ({ request }) => {
    const removed = await deleteCollection(request, tenantA, id());
    expect(removed.status, JSON.stringify(removed.body)).toBeLessThan(300);
    deleted = true;
    const list = await versions(request);
    expect(list[0].attributes.versionNumber).toBe(4);
    expect(list[0].attributes.changeType).toBe('DELETED');
    expect(list[0].attributes.changedFields).toEqual([]);
    expect((list[0].attributes.snapshot as Record<string, unknown>).displayName).toBe('Acc history v1');
    const revert = await call(request, tenantA, 'POST', `/api/collections/${id()}/_revert`, {
      data: { type: 'metadata-reverts', attributes: { version: 1 } },
    });
    expect(revert.status, 'no undelete in Phase 1 (spec Q12)').toBe(404);
  });
});
