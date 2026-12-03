/**
 * P8.11 — view check gaps (kn-dev spec specs/p8/11-view-check-gaps.md §6): a definition the view
 * check passed that the runtime could not draw. These are the black-box cases of the publish path
 * and `POST /api/ui-view-validations`; kn-mcp's `show_view` cases are in
 * acceptance/platform-modules/tests/mcp-view.spec.ts.
 *
 * Kelta Next suite. Every describe takes `forSlice('p8/11')` (../support/slices.ts): tagged
 * `@p8-11`, skipped until the stack has built the slice.
 *
 * Fixture (this file's own): `<p>_events` happenedAt DATETIME, status STRING; no rows.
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
  tenantA,
  uniqueName,
  type ApiResult,
  type UserCollection,
} from '../support/records';
import { forSlice } from '../support/slices';

type Json = Record<string, unknown>;

test.describe('P8.11 view check gaps', forSlice('p8/11'), () => {
  gateOnRecordSlices();

  let events: UserCollection | null = null;
  const views: string[] = [];

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(180_000);
    const context = await playwright.request.newContext();
    try {
      events = await createNamedCollection(context, tenantA, uniqueName('acc_p811_events'), [
        { name: 'status', type: 'STRING' },
        { name: 'happenedAt', type: 'DATETIME' },
      ]);
    } finally {
      await context.dispose();
    }
  });

  test.afterAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      for (const id of views) await call(context, tenantA, 'DELETE', `/api/ui-views/${id}`);
      if (events !== null) await deleteCollection(context, tenantA, events);
    } finally {
      await context.dispose();
    }
  });

  function name(): string {
    if (events === null) throw new Error('fixture not created');
    return events.name;
  }

  /** A view whose one source is a month-bucketed count of the fixture, with `filter` if given. */
  function bucketed(filter?: Json): Json {
    const source: Json = { kind: 'aggregate', collection: name(), groupBy: ['happenedAt'], timeBucket: 'month' };
    if (filter !== undefined) source.filter = filter;
    return { schemaVersion: 1, state: {}, actions: {}, sources: { series: source }, nodes: [] };
  }

  function publish(request: APIRequestContext, definition: Json): Promise<ApiResult> {
    const key = `acc.${uniqueName('p811-view').replace(/_/g, '-')}`;
    return call(request, tenantA, 'POST', '/api/ui-views', { body: { data: { type: 'ui-views', attributes: {
      name: key, displayName: 'Acc bucketed view', active: true, published: true, requiredPermission: null, definition,
    } } } });
  }

  function validate(request: APIRequestContext, definition: Json, published: boolean): Promise<ApiResult> {
    return call(request, tenantA, 'POST', '/api/ui-view-validations', {
      body: { data: { type: 'view-validations', attributes: { definition, published } } },
    });
  }

  /** The validation's diagnostics as `code pointer` (`severity`). */
  function diagnostics(reply: ApiResult): string[] {
    expect(reply.status, show(reply)).toBe(201);
    const data = reply.body.data;
    const attributes = isRecord(data) && isRecord(data.attributes) ? data.attributes : {};
    const list = Array.isArray(attributes.diagnostics) ? attributes.diagnostics.filter(isRecord) : [];
    return list.map((item) => `${String(item.code)} ${String(item.pointer)} ${String(item.severity)}`);
  }

  // R3

  test('an unbounded timeBucket is refused at publish', async ({ request }) => {
    const refused = await publish(request, bucketed());
    expect(refused.status, show(refused)).toBe(422);
    const error = errorsOf(refused).find((item) => item.code === 'VIEW_INVALID');
    expect(error, show(refused)).toMatchObject({
      detail: `timeBucket needs filter[happenedAt][gte] and filter[happenedAt][lt]`,
      meta: { diagnostic: 'VIEW_SOURCE_INVALID' },
    });
    // A lower bound alone is refused at the filter; both bounds publish.
    const lower = await publish(request, bucketed({ happenedAt: { gte: '2026-01-01T00:00:00Z' } }));
    expect(lower.status, show(lower)).toBe(422);
    const made = await publish(request, bucketed({ happenedAt: { gte: '2026-01-01T00:00:00Z', lt: '2027-01-01T00:00:00Z' } }));
    expect(made.status, show(made)).toBe(201);
    views.push(resourceOf(made).id);
  });

  test('an unbounded timeBucket is VIEW_SOURCE_INVALID at its filter in a validation, draft or not', async ({ request }) => {
    const definition = bucketed({ status: { eq: 'open' } });
    for (const published of [true, false]) {
      expect(diagnostics(await validate(request, definition, published))).toEqual(['VIEW_SOURCE_INVALID /sources/series/filter error']);
    }
  });

  // R1

  test('a record path without data is VIEW_SOURCE_PATH_INVALID at its segment', async ({ request }) => {
    const definition: Json = {
      schemaVersion: 1, state: {}, actions: {},
      sources: { one: { kind: 'record', collection: name(), id: { $route: 'id' }, select: ['status'] } },
      nodes: [{ kind: 'text', id: 'status', value: { $source: 'one', path: ['attributes', 'status'] } }],
    };
    expect(diagnostics(await validate(request, definition, true))).toEqual(['VIEW_SOURCE_PATH_INVALID /nodes/0/value/path/0 error']);
    // An unknown attribute is a reference: a draft's warning, a publish's error.
    const unknown = structuredClone(definition);
    (unknown.nodes as Json[])[0].value = { $source: 'one', path: ['data', 'attributes', 'nope'] };
    expect(diagnostics(await validate(request, unknown, true))).toEqual(['VIEW_SOURCE_UNRESOLVED /nodes/0/value/path/2 error']);
    expect(diagnostics(await validate(request, unknown, false))).toEqual(['VIEW_SOURCE_UNRESOLVED /nodes/0/value/path/2 warning']);
  });
});
