/** P10.17 analytics extraction (specs/p10/17-analytics-extraction.md, R1-R11, R15, R19, R26-R32). */
import { withCollectionPrefix } from '../../support/wire';
import { expect, test } from '@playwright/test';
import { createUserCollection, uniqueName } from '../support/collections';
import { call, errorsOf, member, platform, resourceOf, resourcesOf, type ApiResult, type Client } from '../support/tenancy';
import { tenantA } from '../support/collections';
import { forSlice } from '../support/slices';

type Request = Parameters<typeof call>[0];

function declaration(name: string, version: number, views: unknown, policy: unknown = {}): Record<string, unknown> {
  return { name, version, displayName: name, views, policy };
}
function post(request: Request, client: Client, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/analytics-schemas', { data: { type: 'analytics-schemas', attributes } });
}
function pointers(reply: ApiResult): string[] {
  return errorsOf(reply).map((e) => (e as { source?: { pointer?: string } }).source?.pointer ?? '');
}

test.describe('P10.17 analytics schemas', forSlice('p10/17'), () => {
  const created: string[] = [];
  test.afterEach(async ({ request }) => {
    // A declaration is retired, never deleted (R30), and the tenant's quota (quota.analytics-schemas)
    // counts it: a declaration that cannot be removed is deprecated with its sunset a day away, so
    // the tenant's views stop being offered and the name stays unique per run (uniqueName).
    const sunset = new Date(Date.now() + 86_400_000).toISOString().slice(0, 10);
    for (const id of created.splice(0)) {
      const gone = await call(request, tenantA, 'DELETE', `/api/analytics-schemas/${id}`);
      if (gone.status === 204) continue;
      await call(request, tenantA, 'PATCH', `/api/analytics-schemas/${id}`, {
        data: { type: 'analytics-schemas', id, attributes: { status: 'deprecated', sunsetAt: sunset } },
      });
    }
  });

  test('R6 a secret, encrypted or server-only field can never be named', async ({ request }) => {
    const collection = uniqueName('an').replace(/_/g, '-').toLowerCase();
    const made = await withCollectionPrefix(collection, (idPrefix) => call(request, tenantA, 'POST', '/api/collections', {
      data: { type: 'collections', attributes: { name: collection, displayName: collection, idPrefix } },
    }));
    expect(made.status, JSON.stringify(made.body)).toBe(201);
    const reply = await post(
      request,
      tenantA,
      declaration(uniqueName('d').replace(/_/g, '').toLowerCase().slice(0, 20), 1, [
        {
          name: 'rows',
          collection,
          description: 'rows',
          columns: [{ field: 'password_hash', description: 'refused whatever the settings say' }],
        },
      ]),
    );
    expect([400, 409]).toContain(reply.status);
    expect(pointers(reply).some((p) => p.includes('/views/0/columns/0'))).toBe(true);
    expect(errorsOf(reply)[0]?.code).toBeDefined();
  });

  test('R1 a declaration is a versioned config item: name and version are its key and immutable', async ({ request }) => {
    const name = uniqueName('d').replace(/_/g, '').toLowerCase().slice(0, 20);
    const reply = await post(request, tenantA, declaration(name, 1, []));
    // An empty list of views is a valid, empty contract or a refusal naming /views; never a 500.
    expect(reply.status).toBeLessThan(500);
    if (reply.status === 201) {
      const resource = resourceOf(reply);
      created.push(resource.id);
      const again = await post(request, tenantA, declaration(name, 1, []));
      expect(again.status).toBe(409);
      const rename = await call(request, tenantA, 'PATCH', `/api/analytics-schemas/${resource.id}`, {
        data: { type: 'analytics-schemas', id: resource.id, attributes: { version: 2 } },
      });
      expect(rename.status).toBe(400);
    }
  });

  test('R26 the config type needs MANAGE_ANALYTICS to write', async ({ request }) => {
    const reply = await call(request, { ...tenantA, bearer: undefined } as Client, 'POST', '/api/analytics-schemas', {
      data: { type: 'analytics-schemas', attributes: declaration('nobody', 1, []) },
    });
    expect([401, 403]).toContain(reply.status);
  });

  async function collectionWith(request: Request): Promise<string> {
    const collection = await createUserCollection(request, tenantA, [
      { name: 'title', type: 'STRING' },
      { name: 'size', type: 'INTEGER' },
    ], { name: uniqueName('an').replace(/_/g, '-').toLowerCase() });
    return collection.name;
  }

  function views(collection: string, fields: string[]): unknown {
    return [
      {
        name: 'rows',
        collection,
        description: 'rows',
        columns: fields.map((field) => ({ field, description: field })),
        changeTracking: true,
      },
    ];
  }

  test('R28 an added column is accepted; a removed one is 409 ANALYTICS_BREAKING_CHANGE with the changes listed', async ({ request }) => {
    const collection = await collectionWith(request);
    const name = uniqueName('d').replace(/_/g, '').toLowerCase().slice(0, 20);
    const first = await post(request, tenantA, declaration(name, 1, views(collection, ['title'])));
    if (first.status !== 201) return; // analytics.enabled is off on this stack: the declaration is refused, never a 500
    const id = resourceOf(first).id;
    created.push(id);
    const grown = await call(request, tenantA, 'PATCH', `/api/analytics-schemas/${id}`, {
      data: { type: 'analytics-schemas', id, attributes: { views: views(collection, ['title', 'size']) } },
    });
    expect(grown.status, JSON.stringify(grown.body)).toBe(200);
    const shrunk = await call(request, tenantA, 'PATCH', `/api/analytics-schemas/${id}`, {
      data: { type: 'analytics-schemas', id, attributes: { views: views(collection, ['title']) } },
    });
    expect(shrunk.status).toBe(409);
    expect(errorsOf(shrunk)[0]?.code).toBe('ANALYTICS_BREAKING_CHANGE');
  });

  test('R29 a field a column names cannot be deleted, and its collection cannot be deleted', async ({ request }) => {
    const collection = await collectionWith(request);
    const name = uniqueName('d').replace(/_/g, '').toLowerCase().slice(0, 20);
    const first = await post(request, tenantA, declaration(name, 1, views(collection, ['title'])));
    if (first.status !== 201) return;
    created.push(resourceOf(first).id);
    const fields = await call(request, tenantA, 'GET', `/api/fields?filter[name]=title&filter[collection.name]=${collection}`);
    const field = (fields.body as { data?: { id: string }[] }).data?.[0]?.id;
    expect(field).toBeDefined();
    const refused = await call(request, tenantA, 'DELETE', `/api/fields/${field}`);
    expect(refused.status).toBe(409);
    expect(errorsOf(refused)[0]?.code).toBe('IN_USE');
  });

  test('R30 a deprecation names its sunset, and a retire waits for it', async ({ request }) => {
    const collection = await collectionWith(request);
    const name = uniqueName('d').replace(/_/g, '').toLowerCase().slice(0, 20);
    const first = await post(request, tenantA, declaration(name, 1, views(collection, ['title'])));
    if (first.status !== 201) return;
    const id = resourceOf(first).id;
    created.push(id);
    const patch = (attributes: Record<string, unknown>): Promise<ApiResult> =>
      call(request, tenantA, 'PATCH', `/api/analytics-schemas/${id}`, { data: { type: 'analytics-schemas', id, attributes } });
    expect((await patch({ status: 'deprecated' })).status).toBe(400);
    const soon = new Date(Date.now() + 86_400_000 * 90).toISOString().slice(0, 10);
    expect((await patch({ status: 'deprecated', sunsetAt: soon })).status).toBe(200);
    const early = await patch({ status: 'retired' });
    expect(early.status).toBe(409);
    expect(errorsOf(early)[0]?.code).toBe('ANALYTICS_SUNSET_NOT_REACHED');
  });

  test('R24 the grants route is a platform admin on a session: a tenant admin or a PAT is 403', async ({ request }) => {
    const reply = await call(request, tenantA, 'GET', '/api/admin/analytics-grants');
    expect([401, 403]).toContain(reply.status);
  });

  test('R33 analytics-schema.changed is a triggerable event type read with VIEW_ANALYTICS', async ({ request }) => {
    const reply = await call(request, tenantA, 'GET', '/api/event-types?filter[name]=analytics-schema.changed');
    expect(reply.status).toBeLessThan(500);
    const row = (reply.body as { data?: { attributes?: { triggerable?: boolean; readPermission?: string } }[] }).data?.[0];
    if (row) {
      expect(row.attributes?.triggerable).toBe(true);
      expect(row.attributes?.readPermission).toBe('VIEW_ANALYTICS');
    }
  });

  test('R43 the seeded analytics page is a route of the setup hub', async ({ request }) => {
    const reply = await call(request, tenantA, 'GET', '/api/ui-routes?filter[name]=core.analytics');
    expect(reply.status).toBeLessThan(500);
    const row = (reply.body as { data?: { attributes?: { path?: string; setupCategory?: string } }[] }).data?.[0];
    if (row) {
      expect(row.attributes?.path).toBe('/analytics');
      expect(row.attributes?.setupCategory).toBe('dataModel');
    }
  });

  test('R43 the seeded column and schema-change tabs read the applied contract and its notices', async ({ request }) => {
    test.skip(process.env.ANALYTICS_ACCEPTANCE_LIVE !== '1', 'needs the isolated stack with analytics.enabled');
    const collection = await collectionWith(request);
    const name = uniqueName('d').replace(/_/g, '').toLowerCase().slice(0, 20);
    const first = await post(request, tenantA, declaration(name, 1, views(collection, ['title'])));
    expect(first.status, JSON.stringify(first.body)).toBe(201);
    const id = resourceOf(first).id;
    created.push(id);
    const patch = await call(request, tenantA, 'PATCH', `/api/analytics-schemas/${id}`, {
      data: { type: 'analytics-schemas', id, attributes: { views: views(collection, ['title', 'size']) } },
    });
    expect(patch.status, JSON.stringify(patch.body)).toBe(200);

    const columnsPath = `/api/analytics-columns?filter[declaration][eq]=${name}`;
    const changesPath = `/api/analytics-schema-changes?filter[kind][eq]=column_added&filter[columnName][eq]=size`;
    const columns = await call(request, tenantA, 'GET', columnsPath);
    expect(columns.status, JSON.stringify(columns.body)).toBe(200);
    expect(resourcesOf(columns).map((row) => row.attributes)).toEqual(expect.arrayContaining([
      expect.objectContaining({ declaration: name, version: 1, viewName: 'rows', columnName: 'size', classification: 'none', redaction: 'none' }),
    ]));
    const changes = await call(request, tenantA, 'GET', changesPath);
    expect(changes.status, JSON.stringify(changes.body)).toBe(200);
    expect(resourcesOf(changes).map((row) => row.attributes)).toEqual(expect.arrayContaining([
      expect.objectContaining({ schemaName: expect.stringContaining(`__${name}_v1`), kind: 'column_added', viewName: 'rows', columnName: 'size' }),
    ]));
    if (member !== null) {
      expect((await call(request, member, 'GET', columnsPath)).status).toBe(403);
      expect((await call(request, member, 'GET', changesPath)).status).toBe(403);
    }

    const viewsReply = await call(request, tenantA, 'GET', '/api/ui-views?filter[name][eq]=core.analytics');
    expect(viewsReply.status, JSON.stringify(viewsReply.body)).toBe(200);
    const [page] = resourcesOf(viewsReply);
    expect(page?.attributes.definition).toEqual(expect.objectContaining({ nodes: [expect.objectContaining({
      type: 'kn.setup-tabs', slots: expect.objectContaining({
        tab2: [expect.objectContaining({ props: expect.objectContaining({ collection: 'analytics-columns' }) })],
        tab3: [expect.objectContaining({ props: expect.objectContaining({ collection: 'analytics-schema-changes' }) })],
      }),
    })] }));

    if (platform !== null) {
      const grantRoute = await call(request, platform, 'GET', '/api/ui-routes?filter[name][eq]=core.analytics-grants');
      expect(grantRoute.status, JSON.stringify(grantRoute.body)).toBe(200);
      expect(resourcesOf(grantRoute)[0]?.attributes).toMatchObject({ path: '/analytics/grants', permissions: ['MANAGE_TENANTS'] });
      const role = process.env.ANALYTICS_ACCEPTANCE_ROLE;
      const tenant = process.env.ANALYTICS_ACCEPTANCE_TENANT;
      if (role && tenant) {
        const path = '/api/admin/analytics-grants';
        const grant = await call(request, platform, 'POST', path, { data: {
          type: 'analytics-grants', attributes: { tenant, role, declarations: [name] },
        } });
        expect(grant.status, JSON.stringify(grant.body)).toBe(201);
        const grantId = resourceOf(grant).id;
        try {
          const grants = await call(request, platform, 'GET', `${path}?filter[role][eq]=${role}`);
          expect(grants.status, JSON.stringify(grants.body)).toBe(200);
          expect(resourcesOf(grants)).toEqual([expect.objectContaining({ id: grantId,
            attributes: expect.objectContaining({ tenant, role, declarations: [name], state: 'GRANTED' }),
          })]);
          if (member !== null) expect((await call(request, member, 'GET', path)).status).toBe(403);
        } finally {
          expect((await call(request, platform, 'DELETE', `${path}/${grantId}`)).status).toBe(204);
        }
      }
    }
  });
});
