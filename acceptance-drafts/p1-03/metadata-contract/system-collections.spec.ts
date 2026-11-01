/**
 * P1.03 — the `field-types` catalog over HTTP (spec: kn-dev/specs/p1/03-kernel-metadata.md, C6).
 *
 * Draft for kn-acceptance `metadata-contract/`: a Kelta Next suite, run on Kelta Next only.
 * Black-box: HTTP only. Status: not yet run; first runs at the Phase 1 gate. See README.md in
 * this folder. The other system-collection cases are in `../kn/api/system-collections.spec.ts`.
 *
 * `field-types` is a kernel collection, kind config, read-only through the API in Phase 1 (Q5).
 * Each tenant has its own core entries, installed by the core package (Q18).
 */
import { test, expect } from '@playwright/test';
import { BASIC_FIELD_TYPES, call, errorsOf, resourcesOf, tenantA, tenantB, type Client } from '../support';

test.describe('P1.03 field-types catalog (Kelta Next)', () => {
  test('field-types lists the basic types and refuses writes', async ({ request }) => {
    const list = await call(request, tenantA, 'GET', '/api/field-types?page[size]=200');
    expect(list.status, JSON.stringify(list.body)).toBe(200);
    const rows = resourcesOf(list);
    const keys = rows.map((row) => row.attributes.key);
    for (const key of BASIC_FIELD_TYPES) {
      expect(keys).toContain(key);
    }
    const byKey = new Map(rows.map((row) => [String(row.attributes.key), row.attributes]));
    expect(byKey.get('DOUBLE')?.storageType).toBe('float');
    expect(byKey.get('DOUBLE')?.aliases).toContain('number');
    expect(byKey.get('LONG')?.storageType).toBe('integer');
    expect(byKey.get('LOOKUP')?.relationship).toBe('LOOKUP');
    expect(byKey.get('MASTER_DETAIL')?.aliases).toContain('reference');

    const write = await call(request, tenantA, 'POST', '/api/field-types', {
      data: { type: 'field-types', attributes: { key: 'ACC_TYPE', displayName: 'Acc', storageType: 'string' } },
    });
    expect(write.status, JSON.stringify(write.body)).toBe(403);
    expect(errorsOf(write)[0]?.code).toBe('READ_ONLY_COLLECTION');

    // Each tenant reads its own entries: the same keys, other ids (Q18).
    if (tenantB === null) {
      test.info().annotations.push({ type: 'partial', description: 'per-tenant half needs TENANT_B_BASE_URL and TENANT_B_TOKEN' });
      return;
    }
    const fromB = await call(request, tenantB as Client, 'GET', '/api/field-types?page[size]=200');
    expect(fromB.status, JSON.stringify(fromB.body)).toBe(200);
    const idsOfA = new Set(rows.map((row) => row.id));
    for (const row of resourcesOf(fromB)) {
      expect(idsOfA.has(row.id), `B's ${String(row.attributes.key)} has its own id`).toBe(false);
    }
    expect(resourcesOf(fromB).map((row) => row.attributes.key)).toEqual(expect.arrayContaining([...BASIC_FIELD_TYPES]));
  });
});
