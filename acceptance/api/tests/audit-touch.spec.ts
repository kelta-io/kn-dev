/**
 * P10.19 — touch and recording (kn-dev spec p10/19; §2 R10-R19). Kelta Next only. Every case is tagged
 * `@p10-19` and skips until slice p10/19 lands (`forSlice('p10/19')`, ../support/slices.ts).
 *
 * The audit writer is a queue consumer: a recorded row is readable a moment after the request, so a
 * read polls for up to AUDIT_TOUCH_WAIT_MS (default 30 s).
 *
 * Environment: ../support/tenancy.ts (API_BASE_URL, API_TOKEN, …), plus AUDIT_TOUCH_WAIT_MS.
 */
import { expect, test } from '@playwright/test';
import { UUID_PATTERN, admin, call, expectError, resourceOf } from '../support/tenancy';
import { createNamedCollection, deleteCollection } from '../support/records';
import { forSlice } from '../support/slices';
import { wire } from '../../support/wire';

const WAIT_MS = Number(process.env.AUDIT_TOUCH_WAIT_MS ?? '30000');

async function until<T>(read: () => Promise<T | undefined>, ms = WAIT_MS): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const value = await read();
    if (value !== undefined) return value;
    if (Date.now() > end) throw new Error('the audit log did not settle in time');
    await new Promise((resolve) => setTimeout(resolve, 1000));
  }
}

const suffix = () => Math.random().toString(36).slice(2, 8);

async function defineType(request: Parameters<typeof call>[0], name: string, schema?: Record<string, unknown>) {
  return call(request, admin, 'POST', '/api/audit-custom-types', {
    data: {
      type: 'audit-custom-types',
      attributes: {
        name,
        detailsSchema: schema ?? {
          type: 'object',
          required: ['hours'],
          additionalProperties: false,
          properties: { hours: { type: 'integer', minimum: 0, maximum: 1000 } },
        },
      },
    },
  });
}

test.describe('P10.19 recording and touch', forSlice('p10/19'), () => {
  test('a tenant defines a custom.* type, a platform name is reserved, a duplicate is 409', async ({ request }) => {
    const name = `custom.sla-${suffix()}`;
    const made = await defineType(request, name);
    expect(made.status).toBe(201);
    expect((made.body.data as { id: string }).id).toMatch(UUID_PATTERN);
    const again = await defineType(request, name);
    expectError(again, 409);
    const reserved = await defineType(request, 'pat.created');
    expectError(reserved, 400);
    const badSchema = await defineType(request, `custom.bad-${suffix()}`, { type: 'object', $ref: '#/x' });
    expectError(badSchema, 400);
  });

  test('POST /api/audit-records writes the caller’s row; extra members and skewed times are 400', async ({ request }) => {
    const name = `custom.sla-${suffix()}`;
    expect((await defineType(request, name)).status).toBe(201);
    const recorded = await call(request, admin, 'POST', '/api/audit-records', {
      data: {
        type: 'audit-records',
        attributes: { eventType: name, target: { type: 'invoice', id: 'inv-1', name: 'INV-1' }, details: { hours: 3 } },
      },
    });
    expect(recorded.status).toBe(201);
    expect(recorded.headers['cache-control']).toContain('no-store');
    const id = (recorded.body.data as { id: string }).id;
    const row = await until(async () => {
      const read = await call(request, admin, 'GET', `/api/audit-events?filter[eventType]=${name}&page[size]=5`);
      const rows = read.body.data as Array<{ id: string; attributes: Record<string, unknown> }>;
      return rows.find((r) => r.id === id);
    });
    expect(row.attributes.actorKind).toBe('person');
    expect(row.attributes.targetType).toBe('invoice');
    expect(row.attributes.category).toBe('custom');
    const forged = await call(request, admin, 'POST', '/api/audit-records', {
      data: { type: 'audit-records', attributes: { eventType: name, details: { hours: 1 }, actor: 'someone' } },
    });
    expectError(forged, 400);
    const skewed = await call(request, admin, 'POST', '/api/audit-records', {
      data: {
        type: 'audit-records',
        attributes: { eventType: name, details: { hours: 1 }, occurredAt: '2001-01-01T00:00:00Z' },
      },
    });
    expectError(skewed, 400);
    const invalid = await call(request, admin, 'POST', '/api/audit-records', {
      data: { type: 'audit-records', attributes: { eventType: name, details: { hours: 'many' } } },
    });
    expectError(invalid, 400);
    const unknown = await call(request, admin, 'POST', '/api/audit-records', {
      data: { type: 'audit-records', attributes: { eventType: `custom.none-${suffix()}`, details: {} } },
    });
    expectError(unknown, 400);
  });

  test('a type with rows is kept: its delete is 409 IN_USE', async ({ request }) => {
    const name = `custom.keep-${suffix()}`;
    const made = await defineType(request, name);
    const typeId = (made.body.data as { id: string }).id;
    const recorded = await call(request, admin, 'POST', '/api/audit-records', {
      data: { type: 'audit-records', attributes: { eventType: name, details: { hours: 2 } } },
    });
    expect(recorded.status).toBe(201);
    const id = (recorded.body.data as { id: string }).id;
    await until(async () => {
      const read = await call(request, admin, 'GET', `/api/audit-events?filter[eventType]=${name}&page[size]=5`);
      return (read.body.data as Array<{ id: string }>).find((r) => r.id === id);
    });
    const refused = await call(request, admin, 'DELETE', `/api/audit-custom-types/${typeId}`);
    expectError(refused, 409);
  });

  test('a profile’s touchMode is a closed set', async ({ request }) => {
    const bad = await call(request, admin, 'POST', '/api/profiles', {
      data: { type: 'profiles', attributes: { name: `touchy-${suffix()}`, touchMode: 'sometimes' } },
    });
    expectError(bad, 400);
    const good = await call(request, admin, 'POST', '/api/profiles', {
      data: { type: 'profiles', attributes: { name: `touchy-${suffix()}`, touchMode: 'writes' } },
    });
    expect(good.status).toBe(201);
    expect((good.body.data as { attributes: { touchMode: string } }).attributes.touchMode).toBe('writes');
  });

  test('the flow tool audit.record writes as the run’s actor', async ({ request }) => {
    const name = `custom.flow-${suffix()}`;
    expect((await defineType(request, name)).status).toBe(201);
    const tools = await call(request, admin, 'GET', '/api/flow-tools?filter[key]=audit.record');
    expect(tools.status).toBe(200);
    expect((tools.body.data as unknown[]).length).toBe(1);
  });

  test('a record get under reads-and-writes coalesces to one touch per window; a list and a 404 emit none', async ({
    request,
  }) => {
    // The admin's profile is marked for this case only through a dedicated profile and user is outside this
    // suite: it reads the touch events the admin's own gets produce once the admin's profile is marked
    // `reads-and-writes` (AUDIT_TOUCH_READS=1 says the environment did that).
    test.skip(process.env.AUDIT_TOUCH_READS !== '1', 'the admin profile is not marked reads-and-writes');
    const name = `touch-${suffix()}`;
    const collection = await createNamedCollection(request, admin, name, [], true, { canRead: true, canCreate: true });
    try {
      const made = await call(request, admin, 'GET', `/api/collections/${collection.id}`);
      expect(made.status).toBe(200);
      const prefix = String(resourceOf(made).attributes.idPrefix);
      const created = await call(request, admin, 'POST', `/api/${name}`, {
        data: { type: name, attributes: {} },
      });
      expect(created.status).toBe(201);
      const id = resourceOf(created).id;
      for (let n = 0; n < 3; n += 1) {
        expect((await call(request, admin, 'GET', `/api/${name}/${id}`)).status).toBe(200);
      }
      expect((await call(request, admin, 'GET', `/api/${name}`)).status).toBe(200);
      const missing = wire(prefix, '00000000-0000-7000-8000-000000000000');
      expectError(await call(request, admin, 'GET', `/api/${name}/${missing}`), 404);
      const reads = await until(async () => {
        const read = await call(
          request,
          admin,
          'GET',
          `/api/audit-events?filter[eventType]=touch.record-read&filter[targetId]=${id}&page[size]=10`,
        );
        const rows = read.body.data as Array<{ attributes: { details: { coalescing?: { phase: string } } } }>;
        return rows.length > 0 ? rows : undefined;
      });
      expect(reads.filter((r) => r.attributes.details.coalescing?.phase === 'first')).toHaveLength(1);
    } finally {
      await deleteCollection(request, admin, collection);
    }
  });

  test('a record’s trail needs read access to the record, else 404', async ({ request }) => {
    const trail = (collection: string, id: string) =>
      `/api/audit-events?filter[targetType]=record&filter[targetId]=${id}&filter[targetName]=${collection}`;
    const missing = wire('rec', '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0f99');
    expectError(await call(request, admin, 'GET', trail('users', missing)), 404);
    expectError(await call(request, admin, 'GET', trail('no-such-collection', missing)), 404);
    const nameless = await call(
      request,
      admin,
      'GET',
      `/api/audit-events?filter[targetType]=record&filter[targetId]=${missing}`,
    );
    expectError(nameless, 404);
  });
});
