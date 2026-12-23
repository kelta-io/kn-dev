/**
 * P8.35 — view source names (kn-dev spec specs/p8/35-view-composition-gaps.md §6, R1): a view reads
 * any collection that can exist, a hyphen in its name included.
 *
 * Kelta Next suite. The describe takes `forSlice('p8/35')` (../support/slices.ts): tagged `@p8-35`,
 * skipped until the stack has built the slice.
 *
 * Fixture (this file's own): `<p>-visits` status STRING; no rows.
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
  resourceOf,
  show,
  tenantA,
  uniqueName,
  type ApiResult,
  type UserCollection,
} from '../support/records';
import { forSlice } from '../support/slices';

type Json = Record<string, unknown>;

test.describe('P8.35 view source names', forSlice('p8/35'), () => {
  gateOnRecordSlices();

  let visits: UserCollection | null = null;
  const views: string[] = [];

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(180_000);
    const context = await playwright.request.newContext();
    try {
      visits = await createNamedCollection(context, tenantA, uniqueName('acc_p835_visits').replace(/_/g, '-'), [
        { name: 'status', type: 'STRING' },
      ]);
    } finally {
      await context.dispose();
    }
  });

  test.afterAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      for (const id of views) await call(context, tenantA, 'DELETE', `/api/ui-views/${id}`);
      if (visits !== null) await deleteCollection(context, tenantA, visits);
    } finally {
      await context.dispose();
    }
  });

  /** The three kinds of source over `collection`, each read by a text node. */
  function definition(collection: string): Json {
    return {
      schemaVersion: 1, state: {}, actions: {},
      sources: {
        rows: { kind: 'query', collection, select: ['status'], pageSize: 5 },
        one: { kind: 'record', collection, id: { $route: 'id' }, select: ['status'] },
        counts: { kind: 'aggregate', collection, groupBy: ['status'] },
      },
      nodes: [{ kind: 'text', id: 'status', value: { $source: 'one', path: ['data', 'attributes', 'status'] } }],
    };
  }

  function publish(request: APIRequestContext, body: Json): Promise<ApiResult> {
    const name = `acc.${uniqueName('p835-view').replace(/_/g, '-')}`;
    return call(request, tenantA, 'POST', '/api/ui-views', { body: { data: { type: 'ui-views', attributes: {
      name, displayName: 'Acc hyphenated sources', active: true, published: true, requiredPermission: null, definition: body,
    } } } });
  }

  test('a view with a query, a record and an aggregate source on a hyphenated collection publishes', async ({ request }) => {
    const name = visits!.name;
    expect(name).toContain('-');
    const made = await publish(request, definition(name));
    if (made.status === 201) views.push(resourceOf(made).id);
    expect(made.status, show(made)).toBe(201);
  });

  // A plan checks each item against its config type schema, which held the field-name grammar and so
  // refused the hyphen (`422 TREE_INVALID`) that `POST /api/ui-views` let through.
  test('a config plan takes the same view', async ({ request }) => {
    const content = {
      name: `acc.${uniqueName('p835-plan').replace(/_/g, '-')}`, displayName: 'Acc hyphenated sources', area: 'app',
      active: true, published: true, definition: definition(visits!.name),
    };
    const planned = await call(request, tenantA, 'POST', '/api/admin/config/plans', {
      body: { data: { type: 'config-plans', attributes: { items: [{ configType: 'ui-views', content }], deletes: [] } } },
      timeout: 120_000,
    });
    expect(planned.status, show(planned)).toBeLessThan(300);
  });

  test('a name no collection can have is refused at its pointer', async ({ request }) => {
    const refused = await publish(request, definition('Visits.all'));
    expect(refused.status, show(refused)).toBe(422);
    expect(errorsOf(refused).map((item) => (item.meta as Json | undefined)?.diagnostic), show(refused))
      .toContain('VIEW_SOURCE_INVALID');
  });
});
