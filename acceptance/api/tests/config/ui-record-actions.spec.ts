/**
 * P8.23 `ui-record-actions` (specs/p8/23-record-page-work-surface.md, R11-R14, R17): the config
 * type's natural key, its edges, the checks of its `config`, `$record` tokens and `visibleWhen`,
 * and the manifest relationship `recordActions`.
 */
import { expect, test } from '@playwright/test';
import {
  call,
  createUserCollection,
  deleteCollection,
  errorAtPointer,
  show,
  tenantA,
  uniqueName,
  type UserCollection,
} from '../../support/collections';
import { resourceOf } from '../../support/tenancy';
import { forSlice } from '../../support/slices';

type Request = Parameters<typeof call>[0];

test.describe('P8.23 ui-record-actions', forSlice('p8/23'), () => {
  const made: UserCollection[] = [];
  const rows: string[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of rows.splice(0)) await call(request, tenantA, 'DELETE', `/api/ui-record-actions/${id}`);
    for (const collection of made.splice(0).reverse()) await deleteCollection(request, tenantA, collection);
  });

  const nameOf = () => `tenant.${uniqueName('act').replace(/_/g, '-')}`;

  async function shifts(request: Request): Promise<UserCollection> {
    const collection = await createUserCollection(request, tenantA, [
      { name: 'status', type: 'STRING' },
      { name: 'hours', type: 'INTEGER' },
    ]);
    made.push(collection);
    return collection;
  }

  function post(request: Request, attributes: Record<string, unknown>) {
    return call(request, tenantA, 'POST', '/api/ui-record-actions', {
      data: { type: 'ui-record-actions', attributes: { name: nameOf(), label: 'Mark covered', kind: 'update', config: { set: { status: 'covered' } }, ...attributes } },
    });
  }

  async function add(request: Request, attributes: Record<string, unknown>) {
    const reply = await post(request, attributes);
    expect(reply.status, show(reply)).toBe(201);
    const resource = resourceOf(reply);
    rows.push(resource.id);
    return resource;
  }

  test('natural key, defaults, and an immutable name', async ({ request }) => {
    const collection = await shifts(request);
    const row = await add(request, { collection: collection.name });
    expect(row.attributes).toMatchObject({ placement: 'menu', sortOrder: 0, active: true, kind: 'update' });
    const name = (row.attributes as { name: string }).name;
    expect((await post(request, { collection: collection.name, name })).status).toBe(409);
    const rename = await call(request, tenantA, 'PATCH', `/api/ui-record-actions/${row.id}`, {
      data: { type: 'ui-record-actions', id: row.id, attributes: { name: nameOf() } },
    });
    expect(rename.status).toBe(400);
    const untagged = await post(request, { collection: collection.name, name: 'no-dots' });
    expect(untagged.status).toBe(400);
  });

  test('the config has its kind\'s shape; tokens and names are fields of the collection', async ({ request }) => {
    const collection = await shifts(request);
    const mismatch = await post(request, { collection: collection.name, kind: 'flow', config: { set: { status: 'x' } } });
    expect(mismatch.status, show(mismatch)).toBe(400);

    const token = await post(request, { collection: collection.name, config: { set: { status: { $record: 'gone' } } } });
    expect(token.status, show(token)).toBe(400);
    errorAtPointer(token, '/data/attributes/config/set/status', 'recordActionFieldUnknown');
    const unknownSet = await post(request, { collection: collection.name, config: { set: { missing: 1 } } });
    errorAtPointer(unknownSet, '/data/attributes/config/set/missing', 'recordActionFieldUnknown');
    const binding = await post(request, { collection: collection.name, config: { set: { status: { $route: 'id' } } } });
    expect(binding.status, show(binding)).toBe(400);

    const params = await post(request, { collection: collection.name, kind: 'route', config: { route: 'core.app.record', params: { id: { $record: 'nope' } } } });
    errorAtPointer(params, '/data/attributes/config/params/id', 'recordActionFieldUnknown');
    const good = await post(request, { collection: collection.name, kind: 'update', config: { set: { status: 'covered', hours: { $record: 'hours' } } } });
    expect(good.status, show(good)).toBe(201);
    rows.push(resourceOf(good).id);
  });

  test('visibleWhen is a BOOLEAN formula over the collection\'s fields', async ({ request }) => {
    const collection = await shifts(request);
    const fine = await add(request, { collection: collection.name, visibleWhen: "status != 'covered'" });
    expect((fine.attributes as { visibleWhen: string }).visibleWhen).toBe("status != 'covered'");
    for (const when of ['nope == 1', 'hours + 1', "status ==="]) {
      const reply = await post(request, { collection: collection.name, visibleWhen: when });
      expect(reply.status, `${when}: ${show(reply)}`).toBe(400);
      errorAtPointer(reply, '/data/attributes/visibleWhen', 'recordActionWhenInvalid');
    }
  });

  test('the collection and a create-related child are restrict edges; a missing collection is refused', async ({ request }) => {
    const collection = await shifts(request);
    const missing = await post(request, { collection: 'no_such_collection' });
    expect(missing.status, show(missing)).toBe(400);
    const row = await add(request, { collection: collection.name });
    expect(row.id).toBeTruthy();
    const drop = await call(request, tenantA, 'DELETE', `/api/collections/${collection.id}?confirmDestructive=true`);
    expect(drop.status, show(drop)).toBe(409);
  });

  test('the manifest carries the caller\'s actions in order, always present', async ({ request }) => {
    const collection = await shifts(request);
    const second = await add(request, { collection: collection.name, label: 'Second', sortOrder: 2, placement: 'primary' });
    const first = await add(request, { collection: collection.name, label: 'First', sortOrder: 1 });
    const off = await add(request, { collection: collection.name, label: 'Off', sortOrder: 0, active: false });
    expect(off.id).toBeTruthy();
    const manifest = await call(request, tenantA, 'GET', '/api/ui/manifest');
    expect(manifest.status, show(manifest)).toBe(200);
    const body = manifest.body as { data: { relationships: Record<string, { data: { type: string; id: string }[] }> }; included: { type: string; id: string; attributes: Record<string, unknown> }[] };
    const ids = body.data.relationships.recordActions?.data.map((item) => item.id) ?? [];
    expect(ids).toEqual([first.id, second.id]);
    const served = body.included.filter((item) => item.type === 'ui-record-actions');
    expect(served.find((item) => item.id === second.id)?.attributes).toMatchObject({ collection: collection.name, label: 'Second', placement: 'primary', kind: 'update' });
    expect(served.some((item) => item.id === off.id)).toBe(false);
    // `profile` and `active` are decided before serving.
    expect(Object.keys(served[0]?.attributes ?? {})).not.toContain('profile');
  });

  // P8.26 R8, R10: a `selection` action runs over many rows, so it has no record to judge.
  test('scope selection admits update and flow only; no visibleWhen; no $record', async ({ request }) => {
    const collection = await shifts(request);
    const fine = await add(request, { collection: collection.name, scope: 'selection', config: { set: { status: 'covered' } } });
    expect(fine.attributes).toMatchObject({ scope: 'selection', kind: 'update' });
    const route = await post(request, { collection: collection.name, scope: 'selection', kind: 'route', config: { route: 'core.app.record' } });
    expect(route.status, show(route)).toBe(400);
    errorAtPointer(route, '/data/attributes/kind', 'recordActionScopeKind');
    const when = await post(request, { collection: collection.name, scope: 'selection', visibleWhen: "status != 'covered'" });
    expect(when.status, show(when)).toBe(400);
    errorAtPointer(when, '/data/attributes/visibleWhen', 'recordActionScopeWhen');
    const token = await post(request, { collection: collection.name, scope: 'selection', config: { set: { status: { $record: 'status' } } } });
    expect(token.status, show(token)).toBe(400);
    errorAtPointer(token, '/data/attributes/config/set/status', 'recordActionScopeBinding');
    const unknown = await post(request, { collection: collection.name, scope: 'bulk' });
    expect(unknown.status, show(unknown)).toBe(400);
  });

  test('a record action is of scope record unless it says selection; the manifest carries the scope', async ({ request }) => {
    const collection = await shifts(request);
    const plain = await add(request, { collection: collection.name, label: 'Plain', sortOrder: 1 });
    expect(plain.attributes).toMatchObject({ scope: 'record' });
    const bulk = await add(request, { collection: collection.name, label: 'Bulk', sortOrder: 2, scope: 'selection', config: { set: { status: 'covered' } } });
    const manifest = await call(request, tenantA, 'GET', '/api/ui/manifest');
    expect(manifest.status, show(manifest)).toBe(200);
    const body = manifest.body as { included: { type: string; id: string; attributes: Record<string, unknown> }[] };
    const served = body.included.filter((item) => item.type === 'ui-record-actions');
    expect(served.find((item) => item.id === plain.id)?.attributes).toMatchObject({ scope: 'record' });
    // The administrator holds RUN_BULK_ACTIONS, so the selection action is served, as a selection.
    expect(served.find((item) => item.id === bulk.id)?.attributes).toMatchObject({ scope: 'selection' });
  });
});
