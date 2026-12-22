/**
 * P8.26 `GET /api/{collection}/_export` (specs/p8/26-list-selection-mass-edit-export.md, R20–R25,
 * R27): the list as a CSV or JSON file, streamed, capped, audited, with no value in the audit.
 *
 * Status: written with slice p8/26; the cases have not run on a stack.
 */
import { expect, test } from '@playwright/test';
import {
  call,
  createUserCollection,
  deleteCollection,
  show,
  tenantA,
  type UserCollection,
} from '../support/collections';
import { forSlice } from '../support/slices';

type Request = Parameters<typeof call>[0];

test.describe('P8.26 export', forSlice('p8/26'), () => {
  const made: UserCollection[] = [];
  test.afterEach(async ({ request }) => {
    for (const collection of made.splice(0).reverse()) await deleteCollection(request, tenantA, collection);
  });

  async function people(request: Request, rows: Record<string, unknown>[]): Promise<UserCollection> {
    const collection = await createUserCollection(request, tenantA, [
      { name: 'title', type: 'STRING' },
      { name: 'amount', type: 'INTEGER' },
    ]);
    made.push(collection);
    for (const attributes of rows) {
      const reply = await call(request, tenantA, 'POST', `/api/${collection.name}`, { data: { type: collection.name, attributes } });
      expect(reply.status, show(reply)).toBe(201);
    }
    return collection;
  }

  async function raw(request: Request, path: string, accept?: string) {
    return request.get(`${tenantA.base}${path}`, {
      headers: { authorization: `Bearer ${tenantA.token}`, ...(accept ? { accept } : {}) },
    });
  }

  test('csv and json, Accept, 406, parameters validated', async ({ request }) => {
    const collection = await people(request, [{ title: 'a', amount: 1 }, { title: 'b', amount: 2 }]);
    const csv = await raw(request, `/api/${collection.name}/_export?exportColumns=title,amount&sort=title`, 'text/csv');
    expect(csv.status()).toBe(200);
    expect(csv.headers()['content-type']).toContain('text/csv');
    expect(csv.headers()['content-disposition']).toContain('attachment');
    expect(csv.headers()['content-length']).toBeUndefined();
    const lines = (await csv.text()).trim().split('\r\n');
    expect(lines).toEqual(['"title","amount"', '"a","1"', '"b","2"']);
    const json = await raw(request, `/api/${collection.name}/_export?fileFormat=json&exportColumns=title&sort=title`);
    expect(json.status()).toBe(200);
    expect(await json.json()).toEqual([{ title: 'a' }, { title: 'b' }]);
    expect((await raw(request, `/api/${collection.name}/_export`, 'image/png')).status()).toBe(406);
    expect((await raw(request, `/api/${collection.name}/_export?fileFormat=xml`)).status()).toBe(400);
    expect((await raw(request, `/api/${collection.name}/_export?exportColumns=nope`)).status()).toBe(400);
    const bom = await raw(request, `/api/${collection.name}/_export?exportColumns=title&addBom=true`, 'text/csv');
    expect((await bom.body()).subarray(0, 3).toString('hex')).toBe('efbbbf');
  });

  test('formula cells are neutralized', async ({ request }) => {
    const collection = await people(request, [{ title: '=1+1', amount: 1 }]);
    const csv = await raw(request, `/api/${collection.name}/_export?exportColumns=title`, 'text/csv');
    expect(await csv.text()).toContain('"\'=1+1"');
  });

  test('over the cap is 422 DATA_EXPORT_TOO_LARGE before any byte', async ({ request }) => {
    const collection = await people(request, [{ title: 'a', amount: 1 }, { title: 'b', amount: 2 }, { title: 'c', amount: 3 }]);
    const written = await call(request, tenantA, 'POST', '/api/admin/setting-values', {
      data: { type: 'setting-values', attributes: { key: 'data-export.max-rows', scope: 'tenant', value: 2 } },
    });
    expect(written.status, show(written)).toBe(201);
    try {
      const big = await raw(request, `/api/${collection.name}/_export`, 'text/csv');
      expect(big.status()).toBe(422);
      const body = (await big.json()) as { errors: { code: string; meta: { count: number; limit: number } }[] };
      expect(body.errors[0]).toMatchObject({ code: 'DATA_EXPORT_TOO_LARGE', meta: { count: 3, limit: 2 } });
    } finally {
      const id = (written.body as { data: { id: string } }).data.id;
      await call(request, tenantA, 'DELETE', `/api/admin/setting-values/${id}`);
    }
  });

  test('audit events carry no value', async ({ request }) => {
    const collection = await people(request, [{ title: 'secret-title', amount: 1 }]);
    const csv = await raw(request, `/api/${collection.name}/_export`, 'text/csv');
    expect(csv.status()).toBe(200);
    const events = await call(request, tenantA, 'GET', '/api/audit-events?filter[eventType]=data-export.created&sort=-createdAt&page[size]=5');
    expect(events.status, show(events)).toBe(200);
    expect(JSON.stringify(events.body)).toContain('data-export.created');
    expect(JSON.stringify(events.body)).not.toContain('secret-title');
  });
});
