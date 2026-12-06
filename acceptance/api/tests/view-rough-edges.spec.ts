/**
 * P8.18 — view rough edges (kn-dev spec specs/p8/18-view-rough-edges.md §6): the black-box API
 * cases of the four inconsistencies. The view cases go through `POST /api/ui-view-validations`; the
 * list-view cases through `POST /api/list-views`. The runtime cases (binding, pages, zones) are
 * kn-protocol conformance files; the browser case is acceptance/ui-runtime's list-views suite.
 *
 * Kelta Next suite. Every describe takes `forSlice('p8/18')` (../support/slices.ts): tagged
 * `@p8-18`, skipped until the stack has built the slice.
 *
 * Fixture (this file's own): `<p>_deals` with `stage_name` STRING, `closesOn` DATE, `updated`
 * DATETIME, `status` STRING and `rep` LOOKUP to `users`; no rows.
 *
 * Environment: ../support/records.ts's.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  call,
  createNamedCollection,
  deleteCollection,
  errorsOf,
  gateOnRecordSlices,
  isRecord,
  resourceOf,
  show,
  targetOf,
  tenantA,
  uniqueName,
  type ApiResult,
  type UserCollection,
} from '../support/records';
import { forSlice } from '../support/slices';

type Json = Record<string, unknown>;

test.describe('P8.18 view rough edges', forSlice('p8/18'), () => {
  gateOnRecordSlices();

  let deals: UserCollection | null = null;
  const cleanup: string[] = [];

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(180_000);
    const context = await playwright.request.newContext();
    try {
      const users = await call(context, tenantA, 'GET', '/api/collections?filter[name][eq]=users&fields[collections]=name');
      expect(users.status, show(users)).toBe(200);
      const list = Array.isArray(users.body.data) ? users.body.data.filter(isRecord) : [];
      expect(list.length, show(users)).toBe(1);
      deals = await createNamedCollection(context, tenantA, uniqueName('acc_p818_deals'), [
        { name: 'stage_name', type: 'STRING' },
        { name: 'closesOn', type: 'DATE' },
        { name: 'updated', type: 'DATETIME' },
        { name: 'status', type: 'STRING' },
        { name: 'rep', type: 'LOOKUP', relationshipName: 'Rep', relationships: targetOf(String(list[0].id)) },
      ]);
    } finally {
      await context.dispose();
    }
  });

  test.afterAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      for (const path of cleanup) await call(context, tenantA, 'DELETE', path);
      if (deals !== null) await deleteCollection(context, tenantA, deals);
    } finally {
      await context.dispose();
    }
  });

  function fixture(): UserCollection {
    if (deals === null) throw new Error('fixture not created');
    return deals;
  }

  function validate(request: APIRequestContext, definition: Json): Promise<ApiResult> {
    return call(request, tenantA, 'POST', '/api/ui-view-validations', {
      body: { data: { type: 'view-validations', attributes: { definition, published: true } } },
    });
  }

  /** The validation's diagnostics as `code pointer`. */
  async function diagnostics(request: APIRequestContext, definition: Json): Promise<string[]> {
    const reply = await validate(request, definition);
    expect(reply.status, show(reply)).toBe(201);
    const data = reply.body.data;
    const attributes = isRecord(data) && isRecord(data.attributes) ? data.attributes : {};
    const list = Array.isArray(attributes.diagnostics) ? attributes.diagnostics.filter(isRecord) : [];
    return list.map((item) => `${String(item.code)} ${String(item.pointer)}`);
  }

  /** A view with one query source of the fixture filtered by `filter`, and no nodes. */
  function filtered(filter: Json): Json {
    const source = { kind: 'query', collection: fixture().name, select: ['status'], pageSize: 10, filter };
    return { schemaVersion: 1, state: {}, actions: {}, sources: { rows: source }, nodes: [] };
  }

  /** A view whose one node is `type` at `version` with `props`. */
  function single(type: string, version: string, props: Json): Json {
    return {
      schemaVersion: 1, state: {}, actions: {}, sources: {},
      nodes: [{ kind: 'component', id: 'one', type, componentVersion: version, props, slots: {}, events: {} }],
    };
  }

  function listView(filters: Json[]): Json {
    return {
      data: {
        type: 'list-views',
        attributes: { name: uniqueName('acc_p818_view'), displayName: 'Acc relative', columns: ['status'], filters },
        relationships: { collectionId: { data: { type: 'collections', id: fixture().id } } },
      },
    };
  }

  function refused(reply: ApiResult, code: string, pointer: string): void {
    expect(reply.status, show(reply)).toBe(400);
    expect(errorsOf(reply), show(reply)).toEqual(
      expect.arrayContaining([expect.objectContaining({ code, source: expect.objectContaining({ pointer }) })]),
    );
  }

  // R1, R3

  test('an in filter takes an array in a view source', async ({ request }) => {
    expect(await diagnostics(request, filtered({ status: { in: ['open', 'won'] } }))).toEqual([]);
    // The wire form stays valid.
    expect(await diagnostics(request, filtered({ status: { in: 'open,won' } }))).toEqual([]);
  });

  // R2

  test('an in item with a comma is refused at the item', async ({ request }) => {
    expect(await diagnostics(request, filtered({ status: { in: ['open', 'a,b'] } }))).toEqual([
      'VIEW_SOURCE_INVALID /sources/rows/filter/status/in/1',
    ]);
  });

  // R1

  test('an array on eq is refused', async ({ request }) => {
    expect(await diagnostics(request, filtered({ status: { eq: ['open'] } }))).toEqual([
      'VIEW_SOURCE_INVALID /sources/rows/filter/status/eq',
    ]);
  });

  // R5

  test('a binding in a map prop that is not bindable is refused at its member', async ({ request }) => {
    const props = { collection: fixture().name, routes: { detail: 'core.app.record' }, rowParams: { parent: { $route: 'id' } } };
    expect(await diagnostics(request, single('kn.record-list', '1.10.0', props))).toContain(
      'VIEW_BINDING_POSITION /nodes/0/props/rowParams/parent',
    );
  });

  // R6

  test("a record form's starting value may be bound", async ({ request }) => {
    const props = { collection: fixture().name, fieldControls: { status: { value: { $route: 'status' } } } };
    const found = await diagnostics(request, single('kn.record-form', '1.4.0', props));
    expect(found.filter((line) => line.includes('/props/fieldControls')), found.join('\n')).toEqual([]);
  });

  // R17

  test('a stage path takes a field name with an underscore', async ({ request }) => {
    const found = await diagnostics(request, single('kn.stage-path', '1.1.0', { field: 'stage_name', stageSort: 'sort_order' }));
    expect(found.filter((line) => line.startsWith('VIEW_PROP_INVALID')), found.join('\n')).toEqual([]);
  });

  // R10, R11, R12

  test('a list view stores a relative date and the current user', async ({ request }) => {
    const filters = [
      { field: 'closesOn', op: 'gte', value: { $today: 'P0D' } },
      { field: 'closesOn', op: 'lte', value: { $today: 'P14D' } },
      { field: 'updated', op: 'gte', value: { $now: '-PT6H' } },
      { field: 'rep', op: 'eq', value: { $user: 'id' } },
    ];
    const made = await call(request, tenantA, 'POST', '/api/list-views', listView(filters));
    expect(made.status, show(made)).toBe(201);
    cleanup.push(`/api/list-views/${resourceOf(made).id}`);
    expect(resourceOf(made).attributes).toMatchObject({ filters });
  });

  test('a token on the wrong field type is invalidToken at the value', async ({ request }) => {
    const cases: [Json, string][] = [
      [{ field: 'status', op: 'eq', value: { $today: 'P0D' } }, 'a date token on a STRING'],
      [{ field: 'closesOn', op: 'gte', value: { $now: 'PT0S' } }, '$now on a DATE'],
      [{ field: 'status', op: 'eq', value: { $user: 'id' } }, '$user on a STRING'],
      [{ field: 'closesOn', op: 'gte', value: { $today: 'PT6H' } }, 'hours in $today'],
      [{ field: 'closesOn', op: 'gte', value: { $today: 'soon' } }, 'not a duration'],
      [{ field: 'rep', op: 'gt', value: { $user: 'id' } }, '$user with gt'],
    ];
    for (const [filter, why] of cases) {
      const reply = await call(request, tenantA, 'POST', '/api/list-views', listView([filter]));
      expect(reply.status, `${why}: ${show(reply)}`).toBe(400);
      refused(reply, 'invalidToken', '/data/attributes/filters/0/value');
    }
  });
});
