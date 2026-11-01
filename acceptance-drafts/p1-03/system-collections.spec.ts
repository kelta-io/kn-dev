/**
 * P1.03 — system collections over HTTP (spec: kn-dev/specs/p1/03-kernel-metadata.md).
 *
 * Draft for kn-acceptance `api/` (and `metadata-contract/` for the field-types case).
 * Black-box: HTTP only. Status: not yet run. See README.md in this folder.
 *
 * Covers R1–R5, R18–R20 (should pass on both stacks) and C3, C5, C6, C22, C23, C24
 * (new-stack only).
 *
 * Environment (beyond support.ts):
 *   SYSTEM_COLLECTIONS      optional. Collections that must answer a list read (R1). Default:
 *                           all 95 of today's on STACK=today, the Phase 1 set on STACK=kn.
 *   READ_ONLY_COLLECTIONS   optional. Read-only collections to probe (R4). Default
 *                           "migration-steps,security-audit-logs,record-versions"; a collection
 *                           the stack does not serve (404 on read) is skipped.
 *   SERVER_ONLY_PROBES      optional. collection:field pairs that must never be served (R5).
 *   TENANT_SCOPED_PROBE     optional. A tenant-scoped system collection with at least one row
 *                           per tenant (R18). Default "profiles".
 *   ABSENT_COLLECTIONS      optional. Collections no installed package declares (C3). Default
 *                           "chat-messages,mailboxes,seo-pages,campaigns".
 *   RESERVED_NAME_PROBES    optional. System collection names that are not gateway route
 *                           segments, to try as user collection names (C24). Default
 *                           "fields,migration-steps".
 */
import { test, expect } from '@playwright/test';
import {
  BASIC_FIELD_TYPES,
  KN_PHASE1_COLLECTIONS,
  RUN_KN_ONLY,
  STACK,
  SYSTEM_TENANT_ID,
  TODAY_SYSTEM_COLLECTIONS,
  call,
  createCollection,
  definitionRowId,
  deleteCollection,
  errorAt,
  errorsOf,
  listFromEnv,
  resourceOf,
  resourcesOf,
  tenantA,
  tenantB,
  uniqueName,
} from './support';

const SYSTEM_COLLECTIONS = listFromEnv(
  'SYSTEM_COLLECTIONS',
  STACK === 'kn' ? KN_PHASE1_COLLECTIONS : TODAY_SYSTEM_COLLECTIONS,
);
const READ_ONLY_COLLECTIONS = listFromEnv('READ_ONLY_COLLECTIONS', [
  'migration-steps',
  'security-audit-logs',
  'record-versions',
]);
const SERVER_ONLY_PROBES = listFromEnv('SERVER_ONLY_PROBES', [
  'connected-apps:clientSecretHash',
  'credentials:dataEnc',
  'credential-oauth-tokens:accessTokenEnc',
  'credential-oauth-tokens:refreshTokenEnc',
  'oidc-providers:clientSecretEnc',
  'connected-app-tokens:tokenHash',
]);
const TENANT_SCOPED_PROBE = process.env.TENANT_SCOPED_PROBE ?? 'profiles';
const ABSENT_COLLECTIONS = listFromEnv('ABSENT_COLLECTIONS', [
  'chat-messages',
  'mailboxes',
  'seo-pages',
  'campaigns',
]);
const RESERVED_NAME_PROBES = listFromEnv('RESERVED_NAME_PROBES', ['fields', 'migration-steps']);

const AUDIT_FIELDS = ['createdAt', 'createdBy', 'updatedAt', 'updatedBy'] as const;
const RANDOM_ID = '01900000-0000-7000-8000-000000000000';

test.describe('P1.03 system collections', () => {
  for (const name of SYSTEM_COLLECTIONS) {
    test(`every listed system collection answers a list read: ${name}`, async ({ request }) => {
      const result = await call(request, tenantA, 'GET', `/api/${name}?page[size]=1`);
      expect(result.status, JSON.stringify(result.body)).toBe(200);
      expect(Array.isArray(result.body.data)).toBe(true);
    });
  }

  test('a created system record carries the four audit fields', async ({ request }) => {
    const created = await createCollection(request, tenantA);
    try {
      for (const field of AUDIT_FIELDS) {
        expect(created.attributes[field], field).toBeTruthy();
      }
    } finally {
      await deleteCollection(request, tenantA, created.id);
    }
  });

  test('create stamps audit fields', async ({ request }) => {
    const forged = '2001-01-01T00:00:00Z';
    const created = await createCollection(request, tenantA, {
      createdAt: forged,
      createdBy: RANDOM_ID,
    });
    try {
      expect(created.attributes.createdAt).not.toBe(forged);
      expect(created.attributes.createdBy).not.toBe(RANDOM_ID);
      expect(created.attributes.updatedBy).toBe(created.attributes.createdBy);
      expect(Date.parse(String(created.attributes.createdAt))).toBeGreaterThan(Date.parse('2020-01-01T00:00:00Z'));
    } finally {
      await deleteCollection(request, tenantA, created.id);
    }
  });

  test('update keeps createdBy and createdAt', async ({ request }) => {
    const created = await createCollection(request, tenantA);
    try {
      const patched = await call(request, tenantA, 'PATCH', `/api/collections/${created.id}`, {
        data: {
          type: 'collections',
          id: created.id,
          attributes: { displayName: 'Acc renamed', createdAt: '2001-01-01T00:00:00Z', createdBy: RANDOM_ID },
        },
      });
      expect(patched.status, JSON.stringify(patched.body)).toBe(200);
      const after = resourceOf(patched);
      expect(after.attributes.createdAt).toBe(created.attributes.createdAt);
      expect(after.attributes.createdBy).toBe(created.attributes.createdBy);
      expect(after.attributes.displayName).toBe('Acc renamed');
      expect(Date.parse(String(after.attributes.updatedAt))).toBeGreaterThanOrEqual(
        Date.parse(String(created.attributes.updatedAt)),
      );
    } finally {
      await deleteCollection(request, tenantA, created.id);
    }
  });

  for (const name of READ_ONLY_COLLECTIONS) {
    test(`read-only collections refuse every write: ${name}`, async ({ request }) => {
      const read = await call(request, tenantA, 'GET', `/api/${name}?page[size]=1`);
      test.skip(read.status === 404, `${name} is not served on this stack`);
      expect(read.status).toBe(200);
      const writes = [
        call(request, tenantA, 'POST', `/api/${name}`, { data: { type: name, attributes: {} } }),
        call(request, tenantA, 'PUT', `/api/${name}/${RANDOM_ID}`, { data: { type: name, id: RANDOM_ID, attributes: {} } }),
        call(request, tenantA, 'PATCH', `/api/${name}/${RANDOM_ID}`, { data: { type: name, id: RANDOM_ID, attributes: {} } }),
        call(request, tenantA, 'DELETE', `/api/${name}/${RANDOM_ID}`),
      ];
      for (const result of await Promise.all(writes)) {
        expect(result.status, JSON.stringify(result.body)).toBe(403);
        const [error] = errorsOf(result);
        expect(error?.code).toBe('READ_ONLY_COLLECTION');
        expect(error?.title).toBe('Forbidden');
        expect(error?.detail).toBe(`Collection '${name}' is read-only`);
        expect(error?.meta?.requestId).toBeTruthy();
        expect(String(error?.meta?.path)).toContain(`/api/${name}`);
      }
    });
  }

  for (const probe of SERVER_ONLY_PROBES) {
    test(`server-only fields are never served: ${probe}`, async ({ request }) => {
      const [collection, field] = probe.split(':');
      const list = await call(request, tenantA, 'GET', `/api/${collection}?page[size]=50`);
      test.skip(list.status === 404, `${collection} is not served on this stack`);
      expect(list.status).toBe(200);
      for (const record of resourcesOf(list)) {
        expect(Object.keys(record.attributes)).not.toContain(field);
      }
      expect(JSON.stringify(list.body)).not.toContain(`"${field}"`);
      const schema = await call(request, tenantA, 'GET', `/api/collections/${collection}/schema`);
      expect(schema.status).toBe(200);
      expect(JSON.stringify(schema.body)).not.toContain(`"${field}"`);
    });
  }

  test("another tenant's system record is 404", async ({ request }) => {
    test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const list = await call(request, tenantA, 'GET', `/api/${TENANT_SCOPED_PROBE}?page[size]=1`);
    expect(list.status).toBe(200);
    const [row] = resourcesOf(list);
    test.skip(row === undefined, `tenant A has no ${TENANT_SCOPED_PROBE} row`);
    const fromB = await call(request, tenantB!, 'GET', `/api/${TENANT_SCOPED_PROBE}/${row.id}`);
    expect(fromB.status, JSON.stringify(fromB.body)).toBe(404);
    expect(errorsOf(fromB)[0]?.code).toBe('NOT_FOUND');
  });

  test('system definitions are visible from a second tenant', async ({ request }) => {
    test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const systemRowId = await definitionRowId(request, tenantA, 'collections');
    const fromB = await call(request, tenantB!, 'GET', `/api/collections/${systemRowId}`);
    expect(fromB.status, JSON.stringify(fromB.body)).toBe(200);
    expect(resourceOf(fromB).attributes.name).toBe('collections');

    const own = await createCollection(request, tenantA);
    try {
      const ownFromB = await call(request, tenantB!, 'GET', `/api/collections/${own.id}`);
      expect(ownFromB.status, JSON.stringify(ownFromB.body)).toBe(404);
      expect(errorsOf(ownFromB)[0]?.code).toBe('NOT_FOUND');
    } finally {
      await deleteCollection(request, tenantA, own.id);
    }
  });

  test("tenants lists only the caller's tenant", async ({ request }) => {
    test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const fromA = await call(request, tenantA, 'GET', '/api/tenants');
    const fromB = await call(request, tenantB!, 'GET', '/api/tenants');
    test.skip(fromA.status === 403, 'the tenant A token may not list tenants on this stack');
    expect(fromA.status).toBe(200);
    expect(fromB.status).toBe(200);
    const rowsA = resourcesOf(fromA);
    const rowsB = resourcesOf(fromB);
    expect(rowsA).toHaveLength(1);
    expect(rowsB).toHaveLength(1);
    expect(rowsA[0].id).not.toBe(rowsB[0].id);
  });

  test.describe('new-stack only', () => {
    test.skip(!RUN_KN_ONLY, 'new-stack only (spec C3, C5, C6, C22, C23, C24)');

    for (const name of ABSENT_COLLECTIONS) {
      test(`collections outside the installed packages are 404: ${name}`, async ({ request }) => {
        const result = await call(request, tenantA, 'GET', `/api/${name}`);
        expect(result.status, JSON.stringify(result.body)).toBe(404);
      });
    }

    test('system field rows carry catalog keys and descriptions', async ({ request }) => {
      const collectionsRow = await definitionRowId(request, tenantA, 'collections');
      const result = await call(
        request,
        tenantA,
        'GET',
        `/api/fields?filter[collectionId][eq]=${collectionsRow}&page[size]=200`,
      );
      expect(result.status).toBe(200);
      const rows = resourcesOf(result);
      expect(rows.length).toBeGreaterThan(4);
      for (const row of rows) {
        expect(BASIC_FIELD_TYPES, `${String(row.attributes.name)} type`).toContain(row.attributes.type);
      }
      const byName = new Map(rows.map((row) => [String(row.attributes.name), row.attributes]));
      expect(byName.get('createdAt')?.description).toBe('When the record was created.');
      expect(byName.get('currentVersion')?.type).toBe('INTEGER');
      expect(byName.get('displayFieldId')?.type).toBe('LOOKUP');
    });

    test('field-types lists the basic types and refuses writes', async ({ request }) => {
      const list = await call(request, tenantA, 'GET', '/api/field-types?page[size]=200');
      expect(list.status).toBe(200);
      const keys = resourcesOf(list).map((row) => row.attributes.key);
      for (const key of BASIC_FIELD_TYPES) {
        expect(keys).toContain(key);
      }
      const double = resourcesOf(list).find((row) => row.attributes.key === 'DOUBLE');
      expect(double?.attributes.storageType).toBe('float');
      expect(double?.attributes.aliases).toContain('number');
      const write = await call(request, tenantA, 'POST', '/api/field-types', {
        data: { type: 'field-types', attributes: { key: 'ACC_TYPE', displayName: 'Acc', storageType: 'string' } },
      });
      expect(write.status).toBe(403);
      expect(errorsOf(write)[0]?.code).toBe('READ_ONLY_COLLECTION');
    });

    test('a foreign tenantId is refused', async ({ request }) => {
      const result = await call(request, tenantA, 'POST', '/api/collections', {
        data: {
          type: 'collections',
          attributes: { name: uniqueName('acc_p103'), displayName: 'Acc', tenantId: SYSTEM_TENANT_ID },
        },
      });
      expect(result.status, JSON.stringify(result.body)).toBe(400);
      errorAt(result, 'tenantId', 'systemMaintained');
    });

    test('systemCollection cannot be set through the API', async ({ request }) => {
      const result = await call(request, tenantA, 'POST', '/api/collections', {
        data: {
          type: 'collections',
          attributes: { name: uniqueName('acc_p103'), displayName: 'Acc', systemCollection: true },
        },
      });
      expect(result.status, JSON.stringify(result.body)).toBe(400);
      errorAt(result, 'systemCollection', 'systemMaintained');
    });

    test('system definition rows refuse API writes', async ({ request }) => {
      const systemRowId = await definitionRowId(request, tenantA, 'collections');
      const current = resourceOf(await call(request, tenantA, 'GET', `/api/collections/${systemRowId}`));
      // Same value on purpose: if the stack wrongly accepts the write, nothing changes.
      const result = await call(request, tenantA, 'PATCH', `/api/collections/${systemRowId}`, {
        data: { type: 'collections', id: systemRowId, attributes: { displayName: current.attributes.displayName } },
      });
      expect(result.status, JSON.stringify(result.body)).toBe(403);
      expect(errorsOf(result)[0]?.code).toBe('FORBIDDEN');
    });

    for (const name of RESERVED_NAME_PROBES) {
      test(`a user collection cannot take a system collection name: ${name}`, async ({ request }) => {
        const result = await call(request, tenantA, 'POST', '/api/collections', {
          data: { type: 'collections', attributes: { name, displayName: 'Acc', active: true } },
        });
        if (result.status === 201) {
          await deleteCollection(request, tenantA, resourceOf(result).id);
        }
        expect(result.status, JSON.stringify(result.body)).toBe(400);
        expect(errorsOf(result).map((error) => error.code)).toContain('RESERVED_COLLECTION_NAME');
      });
    }
  });
});
