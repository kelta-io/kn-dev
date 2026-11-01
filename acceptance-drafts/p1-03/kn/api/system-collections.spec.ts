/**
 * P1.03 — system collections over HTTP (spec: kn-dev/specs/p1/03-kernel-metadata.md).
 *
 * Draft for kn-acceptance `kn/api/`: a Kelta Next suite, run on Kelta Next only. Black-box: HTTP
 * only. Status: not yet run; first runs at the Phase 1 gate (slices 04, 06, 07, 08, 09a and 10).
 * See README.md in this folder. The `field-types` case (C6) is in
 * `../../metadata-contract/field-types.spec.ts`.
 *
 * Covers R1–R5, R18–R20 and C3, C5, C22, C23, C24, C26, C31. Every tenant has its own
 * definition rows for the system collections served to it (C26): there is no system tenant and
 * no shared row.
 *
 * Environment (beyond support.ts):
 *   SYSTEM_COLLECTIONS      optional. Collections that must answer a list read and have a
 *                           definition row in each tenant (R1, R19). Default: the Phase 1 set
 *                           (the kernel plus slice 04's setting-values, spec Q2).
 *   READ_ONLY_COLLECTIONS   optional. Read-only collections to probe (R4). Default
 *                           "field-types" (read-only in Phase 1, spec Q5). One not served yet
 *                           (404) skips.
 *   SERVER_ONLY_PROBES      optional. collection:field pairs that must never be served (R5). The
 *                           default names collections of later slices; each skips until served.
 *   TENANT_SCOPED_PROBE     optional. A tenant-scoped system collection with at least one row
 *                           per tenant (R18). Default "profiles" (core package records, Q2).
 *   ABSENT_COLLECTIONS      optional. Collections no package installed for tenant A declares
 *                           (C3). Default: module collections (Appendix A).
 *   RESERVED_NAME_PROBES    optional. System collection names that are not gateway route
 *                           segments, to try as user collection names (C24): kernel names and a
 *                           core-package name. Default "fields,field-types,setting-values". One
 *                           not served yet skips.
 */
import { test, expect } from '@playwright/test';
import {
  KN_PHASE1_COLLECTIONS,
  UNKNOWN_ID,
  UUID_PATTERN,
  call,
  createUserCollection,
  definitionRow,
  deleteCollection,
  errorAt,
  errorsOf,
  listFromEnv,
  ownTenantId,
  resourceOf,
  resourcesOf,
  tenantA,
  tenantB,
  uniqueName,
  type Client,
  type Resource,
} from '../../support';

const SYSTEM_COLLECTIONS = listFromEnv('SYSTEM_COLLECTIONS', KN_PHASE1_COLLECTIONS);
const READ_ONLY_COLLECTIONS = listFromEnv('READ_ONLY_COLLECTIONS', ['field-types']);
const SERVER_ONLY_PROBES = listFromEnv('SERVER_ONLY_PROBES', [
  'connected-apps:clientSecretHash',
  'connected-app-tokens:tokenHash',
  'credentials:dataEnc',
  'credential-oauth-tokens:accessTokenEnc',
  'credential-oauth-tokens:refreshTokenEnc',
]);
const TENANT_SCOPED_PROBE = process.env.TENANT_SCOPED_PROBE ?? 'profiles';
const ABSENT_COLLECTIONS = listFromEnv('ABSENT_COLLECTIONS', [
  'chat-messages',
  'mailboxes',
  'seo-pages',
  'campaigns',
]);
const RESERVED_NAME_PROBES = listFromEnv('RESERVED_NAME_PROBES', ['fields', 'field-types', 'setting-values']);

const AUDIT_FIELDS = ['createdAt', 'createdBy', 'updatedAt', 'updatedBy'] as const;
/** The audit fields' descriptions (reference `SYS/SystemCollectionBuilders.java:32-39`). */
const AUDIT_DESCRIPTIONS: Readonly<Record<string, string>> = {
  createdAt: 'When the record was created.',
  createdBy: 'User who created the record.',
  updatedAt: 'When the record was last modified.',
  updatedBy: 'User who last modified the record.',
};
/** The kept kernel fields (spec kernel contract, C31), besides the audit fields. */
const KEPT_TENANT_FIELDS = ['slug', 'name', 'edition', 'status', 'parentTenantId'];
const KEPT_USER_FIELDS = [
  'tenantId', 'email', 'userType', 'username', 'firstName', 'lastName', 'status', 'locale',
  'timezone', 'profileId', 'managerId', 'lastLoginAt', 'loginCount', 'mfaEnabled',
];

/** Whether the stack serves a collection to tenant A yet; later slices add collections. */
async function served(request: Parameters<typeof call>[0], name: string): Promise<boolean> {
  const read = await call(request, tenantA, 'GET', `/api/${name}?page[size]=1`);
  return read.status !== 404;
}

/** The field rows of a definition row. */
async function fieldRows(request: Parameters<typeof call>[0], client: Client, collectionId: string): Promise<Resource[]> {
  const result = await call(request, client, 'GET', `/api/fields?filter[collectionId][eq]=${collectionId}&page[size]=200`);
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  return resourcesOf(result);
}

test.describe('P1.03 system collections (Kelta Next)', () => {
  for (const name of SYSTEM_COLLECTIONS) {
    test(`every listed system collection answers a list read: ${name}`, async ({ request }) => {
      const result = await call(request, tenantA, 'GET', `/api/${name}?page[size]=1`);
      expect(result.status, JSON.stringify(result.body)).toBe(200);
      expect(Array.isArray(result.body.data)).toBe(true);
    });
  }

  test('a created system record carries the four audit fields', async ({ request }) => {
    const created = await createUserCollection(request, tenantA);
    try {
      for (const field of AUDIT_FIELDS) {
        expect(created.record.attributes[field], field).toBeTruthy();
      }
      expect(String(created.record.attributes.createdBy)).toMatch(UUID_PATTERN);
    } finally {
      await deleteCollection(request, tenantA, created.id);
    }
  });

  test('create stamps audit fields', async ({ request }) => {
    const forged = '2001-01-01T00:00:00Z';
    const created = await createUserCollection(request, tenantA, [], { createdAt: forged, createdBy: UNKNOWN_ID });
    try {
      const { attributes } = created.record;
      expect(attributes.createdAt).not.toBe(forged);
      expect(attributes.createdBy).not.toBe(UNKNOWN_ID);
      expect(attributes.updatedBy).toBe(attributes.createdBy);
      expect(attributes.updatedAt).toBe(attributes.createdAt);
      expect(Date.parse(String(attributes.createdAt))).toBeGreaterThan(Date.parse('2020-01-01T00:00:00Z'));
    } finally {
      await deleteCollection(request, tenantA, created.id);
    }
  });

  test('update keeps createdBy and createdAt', async ({ request }) => {
    const created = await createUserCollection(request, tenantA);
    try {
      const patched = await call(request, tenantA, 'PATCH', `/api/collections/${created.id}`, {
        data: {
          type: 'collections',
          id: created.id,
          attributes: { displayName: 'Acc renamed', createdAt: '2001-01-01T00:00:00Z', createdBy: UNKNOWN_ID },
        },
      });
      expect(patched.status, JSON.stringify(patched.body)).toBe(200);
      const after = resourceOf(patched);
      expect(after.id).toBe(created.id);
      expect(after.attributes.createdAt).toBe(created.record.attributes.createdAt);
      expect(after.attributes.createdBy).toBe(created.record.attributes.createdBy);
      expect(after.attributes.displayName).toBe('Acc renamed');
      expect(Date.parse(String(after.attributes.updatedAt))).toBeGreaterThanOrEqual(
        Date.parse(String(created.record.attributes.updatedAt)),
      );
    } finally {
      await deleteCollection(request, tenantA, created.id);
    }
  });

  for (const name of READ_ONLY_COLLECTIONS) {
    test(`read-only collections refuse every write: ${name}`, async ({ request }) => {
      test.skip(!(await served(request, name)), `${name} is not served yet (its slice has not landed)`);
      const writes = [
        call(request, tenantA, 'POST', `/api/${name}`, { data: { type: name, attributes: {} } }),
        call(request, tenantA, 'PUT', `/api/${name}/${UNKNOWN_ID}`, { data: { type: name, id: UNKNOWN_ID, attributes: {} } }),
        call(request, tenantA, 'PATCH', `/api/${name}/${UNKNOWN_ID}`, { data: { type: name, id: UNKNOWN_ID, attributes: {} } }),
        call(request, tenantA, 'DELETE', `/api/${name}/${UNKNOWN_ID}`),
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
      test.skip(list.status === 404, `${collection} is not served yet (its slice has not landed)`);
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
    expect(row, `tenant A has a ${TENANT_SCOPED_PROBE} row`).toBeDefined();
    const fromB = await call(request, tenantB as Client, 'GET', `/api/${TENANT_SCOPED_PROBE}/${row.id}`);
    expect(fromB.status, JSON.stringify(fromB.body)).toBe(404);
    expect(errorsOf(fromB)[0]?.code).toBe('NOT_FOUND');
  });

  test('each tenant reads its own system definitions', async ({ request }) => {
    // R19 (revised): each tenant reads its own definition rows; the other tenant's are 404.
    test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const b = tenantB as Client;
    for (const name of SYSTEM_COLLECTIONS) {
      const own = await definitionRow(request, b, name);
      expect(own.attributes.path, name).toBe(`/api/${name}`);
      expect(own.attributes.active, name).toBe(true);
      expect((await fieldRows(request, b, own.id)).length, `${name} field rows`).toBeGreaterThan(4);
    }
    const ofA = await definitionRow(request, tenantA, 'collections');
    const fromB = await call(request, b, 'GET', `/api/collections/${ofA.id}`);
    expect(fromB.status, JSON.stringify(fromB.body)).toBe(404);
    expect(errorsOf(fromB)[0]?.code).toBe('NOT_FOUND');

    const userCollection = await createUserCollection(request, tenantA);
    try {
      const userFromB = await call(request, b, 'GET', `/api/collections/${userCollection.id}`);
      expect(userFromB.status, JSON.stringify(userFromB.body)).toBe(404);
      expect(errorsOf(userFromB)[0]?.code).toBe('NOT_FOUND');
    } finally {
      await deleteCollection(request, tenantA, userCollection.id);
    }
  });

  test("tenants lists only the caller's tenant", async ({ request }) => {
    test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const idA = await ownTenantId(request, tenantA);
    const idB = await ownTenantId(request, tenantB as Client);
    expect(idA).not.toBe(idB);
    const crossRead = await call(request, tenantA, 'GET', `/api/tenants/${idB}`);
    expect(crossRead.status, JSON.stringify(crossRead.body)).toBe(404);
  });

  for (const name of ABSENT_COLLECTIONS) {
    test(`collections outside the installed packages are 404: ${name}`, async ({ request }) => {
      const result = await call(request, tenantA, 'GET', `/api/${name}`);
      expect(result.status, JSON.stringify(result.body)).toBe(404);
    });
  }

  test('system field rows carry catalog keys and descriptions', async ({ request }) => {
    const catalog = await call(request, tenantA, 'GET', '/api/field-types?page[size]=200');
    expect(catalog.status, JSON.stringify(catalog.body)).toBe(200);
    const keys = new Set(resourcesOf(catalog).map((row) => String(row.attributes.key)));
    for (const name of SYSTEM_COLLECTIONS) {
      const rows = await fieldRows(request, tenantA, (await definitionRow(request, tenantA, name)).id);
      for (const row of rows) {
        expect(keys, `${name}.${String(row.attributes.name)} type ${String(row.attributes.type)}`).toContain(
          String(row.attributes.type),
        );
      }
      const byName = new Map(rows.map((row) => [String(row.attributes.name), row.attributes]));
      for (const field of AUDIT_FIELDS) {
        expect(byName.get(field)?.description, `${name}.${field} description`).toBe(AUDIT_DESCRIPTIONS[field]);
      }
    }
    const collectionsFields = await fieldRows(request, tenantA, (await definitionRow(request, tenantA, 'collections')).id);
    const types = new Map(collectionsFields.map((row) => [String(row.attributes.name), row.attributes.type]));
    expect(types.get('currentVersion')).toBe('INTEGER');
    expect(types.get('displayFieldId')).toBe('LOOKUP');
  });

  test('a foreign tenantId is refused', async ({ request }) => {
    // C22: the tenant column comes from the bound tenant; another value is refused.
    const foreign = tenantB === null ? UNKNOWN_ID : await ownTenantId(request, tenantB);
    const refused = await call(request, tenantA, 'POST', '/api/collections', {
      data: {
        type: 'collections',
        attributes: { name: uniqueName('acc_p103'), displayName: 'Acc', tenantId: foreign },
      },
    });
    if (refused.status === 201) await deleteCollection(request, tenantA, resourceOf(refused).id);
    expect(refused.status, JSON.stringify(refused.body)).toBe(400);
    errorAt(refused, 'tenantId', 'systemMaintained');

    const own = await call(request, tenantA, 'POST', '/api/collections', {
      data: {
        type: 'collections',
        attributes: { name: uniqueName('acc_p103'), displayName: 'Acc', tenantId: await ownTenantId(request, tenantA) },
      },
    });
    if (own.status === 201) await deleteCollection(request, tenantA, resourceOf(own).id);
    expect(own.status, `the bound tenant's own id is accepted: ${JSON.stringify(own.body)}`).toBe(201);
  });

  test('systemCollection cannot be set through the API', async ({ request }) => {
    const result = await call(request, tenantA, 'POST', '/api/collections', {
      data: {
        type: 'collections',
        attributes: { name: uniqueName('acc_p103'), displayName: 'Acc', systemCollection: true },
      },
    });
    if (result.status === 201) await deleteCollection(request, tenantA, resourceOf(result).id);
    expect(result.status, JSON.stringify(result.body)).toBe(400);
    errorAt(result, 'systemCollection', 'systemMaintained');
  });

  test('system definition rows refuse API writes', async ({ request }) => {
    // Same values on purpose: if the stack wrongly accepts a write, nothing changes.
    const row = await definitionRow(request, tenantA, 'collections');
    const collectionWrite = await call(request, tenantA, 'PATCH', `/api/collections/${row.id}`, {
      data: { type: 'collections', id: row.id, attributes: { displayName: row.attributes.displayName } },
    });
    expect(collectionWrite.status, JSON.stringify(collectionWrite.body)).toBe(403);
    const [error] = errorsOf(collectionWrite);
    expect(error?.code).toBe('FORBIDDEN');
    expect(error?.detail).toBe(
      "Collection 'collections' is defined by the core metadata package and cannot be changed through the API",
    );

    const [field] = await fieldRows(request, tenantA, row.id);
    expect(field, 'a field row of collections').toBeDefined();
    const fieldWrite = await call(request, tenantA, 'PATCH', `/api/fields/${field.id}`, {
      data: { type: 'fields', id: field.id, attributes: { displayName: field.attributes.displayName } },
    });
    expect(fieldWrite.status, JSON.stringify(fieldWrite.body)).toBe(403);
    const [fieldError] = errorsOf(fieldWrite);
    expect(fieldError?.code).toBe('FORBIDDEN');
    expect(fieldError?.detail).toBe(
      `Field '${String(field.attributes.name)}' on collection 'collections' is a system definition and cannot be written through the API`,
    );
  });

  for (const name of RESERVED_NAME_PROBES) {
    test(`a user collection cannot take a system collection name: ${name}`, async ({ request }) => {
      test.skip(!(await served(request, name)), `${name} is not served yet (its slice has not landed)`);
      const result = await call(request, tenantA, 'POST', '/api/collections', {
        data: { type: 'collections', attributes: { name, displayName: 'Acc' } },
      });
      if (result.status === 201) await deleteCollection(request, tenantA, resourceOf(result).id);
      expect(result.status, JSON.stringify(result.body)).toBe(400);
      expect(errorsOf(result).map((error) => error.code)).toContain('RESERVED_COLLECTION_NAME');
    });
  }

  test('each tenant has its own system definition rows', async ({ request }) => {
    // C26: same name, different ids; each tenant's id is 404 for the other.
    test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const b = tenantB as Client;
    for (const name of SYSTEM_COLLECTIONS) {
      const ofA = await definitionRow(request, tenantA, name);
      const ofB = await definitionRow(request, b, name);
      expect(ofA.id, name).not.toBe(ofB.id);
      expect((await call(request, tenantA, 'GET', `/api/collections/${ofB.id}`)).status, `A reads B's ${name}`).toBe(404);
      expect((await call(request, b, 'GET', `/api/collections/${ofA.id}`)).status, `B reads A's ${name}`).toBe(404);
    }
    const [fieldOfA] = await fieldRows(request, tenantA, (await definitionRow(request, tenantA, 'fields')).id);
    expect((await call(request, b, 'GET', `/api/fields/${fieldOfA.id}`)).status, "B reads A's field row").toBe(404);
  });

  test('tenants and users carry no settings, limits or IP allowlist attribute', async ({ request }) => {
    // C31: only the kept kernel fields are served.
    const tenants = await call(request, tenantA, 'GET', '/api/tenants');
    expect(tenants.status, JSON.stringify(tenants.body)).toBe(200);
    for (const row of resourcesOf(tenants)) {
      for (const dropped of ['settings', 'limits', 'ipAllowlistEnabled', 'ipAllowlistCidrs']) {
        expect(Object.keys(row.attributes)).not.toContain(dropped);
      }
      for (const key of Object.keys(row.attributes)) {
        expect([...KEPT_TENANT_FIELDS, ...AUDIT_FIELDS], `tenants.${key}`).toContain(key);
      }
    }
    const users = await call(request, tenantA, 'GET', '/api/users?page[size]=20');
    expect(users.status, JSON.stringify(users.body)).toBe(200);
    expect(resourcesOf(users).length).toBeGreaterThan(0);
    for (const row of resourcesOf(users)) {
      expect(Object.keys(row.attributes)).not.toContain('settings');
      for (const key of Object.keys(row.attributes)) {
        expect([...KEPT_USER_FIELDS, ...AUDIT_FIELDS], `users.${key}`).toContain(key);
      }
    }
  });
});
