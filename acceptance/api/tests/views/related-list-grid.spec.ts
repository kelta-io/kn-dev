/**
 * P8.15 — the line grid's props on save (kn-dev spec specs/p8/15-line-grid.md R1; inventory row
 * `shell.related-list-editing`).
 *
 * Kelta Next suite. A view that places `kn.related-list` with `orderField` is checked on save:
 * the field must be one of the child collection's, numeric and stored. kn-core's unit test
 * `core_views::tests::related_list_edit_props_are_checked` holds every other refusal; this file
 * proves the rule through `POST /api/ui-views`. Skipped until the stack builds p8/15. Every view
 * this file writes is named `acc.<prefix>-…` and deleted after.
 *
 * Environment: ../support/records.ts's.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  call,
  createNamedCollection,
  deleteCollection,
  expectError,
  resourceOf,
  show,
  targetOf,
  tenantA,
  uniqueName,
  type ApiResult,
  type UserCollection,
} from '../../support/records';
import { forSlice } from '../../support/slices';

type Json = Record<string, unknown>;

test.describe('P8.15 related list grid props', forSlice('p8/15'), () => {
  test.describe.configure({ mode: 'serial' });

  const prefix = uniqueName('p815').replace(/_/g, '-').toLowerCase();
  const views: string[] = [];
  let quotes: UserCollection | null = null;
  let lines: UserCollection | null = null;

  /** A record page of a quote with one related list over its lines, `props` over the defaults. */
  function definition(props: Json): Json {
    return {
      schemaVersion: 1,
      state: {},
      sources: {},
      actions: {},
      nodes: [
        {
          kind: 'component',
          id: 'quote',
          type: 'kn.record-detail',
          componentVersion: '1.5.0',
          props: { collection: quotes?.name, id: { $route: 'id' } },
          events: {},
          slots: {
            body: [
              {
                kind: 'component',
                id: 'lines',
                type: 'kn.related-list',
                componentVersion: '1.2.0',
                props: { collection: lines?.name, field: 'quote', edit: true, ...props },
                slots: {},
                events: {},
              },
            ],
          },
        },
      ],
    };
  }

  async function save(request: APIRequestContext, rest: string, props: Json): Promise<ApiResult> {
    const result = await call(request, tenantA, 'POST', '/api/ui-views', {
      body: {
        data: {
          type: 'ui-views',
          attributes: { name: `acc.${prefix}-${rest}`, displayName: rest, published: true, definition: definition(props) },
        },
      },
    });
    if (result.status === 201) views.push(resourceOf(result).id);
    return result;
  }

  const POINTER = '/data/attributes/definition/nodes/0/slots/body/0/props/orderField';

  test.beforeAll(async ({ request }) => {
    const base = prefix.replace(/-/g, '_');
    quotes = await createNamedCollection(request, tenantA, `${base}_quotes`, [{ name: 'title', type: 'STRING' }]);
    lines = await createNamedCollection(request, tenantA, `${base}_lines`, [
      { name: 'name', type: 'STRING' },
      { name: 'position', type: 'DOUBLE' },
      { name: 'rank', type: 'INTEGER' },
      { name: 'doubled', type: 'FORMULA', formula: { expression: 'rank * 2', returnType: 'NUMBER' } },
      { name: 'quote', type: 'LOOKUP', relationshipName: 'Quote', relationships: targetOf(quotes.id) },
    ]);
  });

  test.afterAll(async ({ request }) => {
    for (const id of views) await call(request, tenantA, 'DELETE', `/api/ui-views/${id}`);
    if (lines !== null) await deleteCollection(request, tenantA, lines);
    if (quotes !== null) await deleteCollection(request, tenantA, quotes);
  });

  test("a related list's order field must be numeric and stored", async ({ request }) => {
    // Numeric and stored: a float and an integer are accepted.
    for (const field of ['position', 'rank']) {
      const saved = await save(request, `ok-${field}`, { orderField: field });
      expect(saved.status, show(saved)).toBe(201);
    }
    // A text field is not numeric; a formula is not stored; the reference itself is not a position.
    for (const field of ['name', 'doubled', 'quote']) {
      const error = expectError(await save(request, `bad-${field}`, { orderField: field }), 422, 'VIEW_PROP_INVALID');
      expect(error.source?.pointer, field).toBe(POINTER);
    }
    // A name the collection lacks.
    const unknown = expectError(await save(request, 'unknown', { orderField: 'gone' }), 422, 'VIEW_FIELD_UNKNOWN');
    expect(unknown.source?.pointer).toBe(POINTER);
    // With an order field, a different sort field is refused.
    const sorted = await save(request, 'sorted', { orderField: 'position', sortField: 'rank' });
    expect(sorted.status, show(sorted)).toBe(422);
  });
});
