// Spec p2/35 R16: the collection's "Record page" step opens the assigned view, else its own
// unassigned record page, else a new one from the core's default page of the definition (kn-dev
// spec ops/ui-ledger R23, `CoreRuntime.defaultRecordView`), and never a second one.
import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiHandler, apiError, jsonApi, list } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { RecordPageStart } from './RecordPageStart.tsx';

/** The attributes a recorded write sent. */
const attributesOf = (request: { readonly body: unknown } | undefined): unknown =>
  (request?.body as { data?: { attributes?: unknown } } | undefined)?.data?.attributes;

const ID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a';
const PROPS = { collection: ID, editRoute: 'core.views.edit' };

const SCHEMA = {
  name: 'orders',
  displayName: 'Orders',
  systemCollection: false,
  readOnly: false,
  displayField: 'subject',
  kind: 'data',
  tenancy: 'tenant',
  fields: [{ name: 'subject', displayName: 'Subject', type: 'STRING', required: true }],
};

const view = (name: string, collection: string) => ({
  type: 'ui-views',
  id: 'v1',
  attributes: {
    name,
    displayName: 'Orders record page',
    area: 'app',
    published: false,
    definition: {
      schemaVersion: 1,
      state: {},
      sources: {},
      actions: {},
      nodes: [
        {
          kind: 'component',
          id: 'record',
          type: 'kn.record-detail',
          componentVersion: '1.3.0',
          props: { collection, id: { $route: 'id' } },
          slots: {},
          events: {},
        },
      ],
    },
  },
});

function api(overrides: Record<string, ApiHandler> = {}): Record<string, ApiHandler> {
  return {
    [`GET /api/collections/${ID}`]: () =>
      jsonApi(200, { data: { type: 'collections', id: ID, attributes: { name: 'orders', displayName: 'Orders' } } }),
    'GET /api/ui-slot-assignments': () => list([], '/api/ui-slot-assignments'),
    'GET /api/ui-views': () => list([], '/api/ui-views'),
    'GET /api/collection-definitions/orders': () =>
      jsonApi(200, { data: { type: 'collection-definitions', id: 'orders', attributes: SCHEMA } }),
    'POST /api/ui-views': (request) =>
      jsonApi(201, { data: { ...(request.body as { data: object }).data, id: 'v-new' } }),
    ...overrides,
  };
}

describe('kn.record-page-start', () => {
  it('opens the view assigned to every profile', async () => {
    const { router, requests } = renderBlock(RecordPageStart, PROPS, {
      api: api({
        'GET /api/ui-slot-assignments': () =>
          list(
            [
              {
                type: 'ui-slot-assignments',
                id: 'a0',
                attributes: {
                  name: 'tenant.sales',
                  slot: 'detail.page',
                  collection: 'orders',
                  profile: 'sales',
                  active: true,
                  target: { kind: 'view', ref: 'tenant.sales-page' },
                },
              },
              {
                type: 'ui-slot-assignments',
                id: 'a1',
                attributes: {
                  name: 'tenant.orders',
                  slot: 'detail.page',
                  collection: 'orders',
                  profile: null,
                  active: true,
                  target: { kind: 'view', ref: 'tenant.orders-page' },
                },
              },
            ],
            '/api/ui-slot-assignments',
          ),
      }),
    });
    await waitFor(() => expect(router.state.location.pathname).toBe('/views/tenant.orders-page/edit'));
    const read = requests.find((request) => request.path === '/api/ui-slot-assignments');
    expect(read?.query.get('filter[slot][eq]')).toBe('detail.page');
    expect(read?.query.get('filter[collection][eq]')).toBe('orders');
    expect(requests.some((request) => request.method === 'POST')).toBe(false);
  });

  it('starts a new unpublished view from the generated page', async () => {
    const { router, requests } = renderBlock(RecordPageStart, PROPS, { api: api() });
    await waitFor(() => expect(router.state.location.pathname).toBe('/views/tenant.record-page.orders/edit'));
    const created = requests.filter((request) => request.method === 'POST' && request.path === '/api/ui-views');
    expect(created).toHaveLength(1);
    const attributes = attributesOf(created[0]) as Record<string, unknown>;
    expect(attributes).toMatchObject({
      name: 'tenant.record-page.orders',
      displayName: 'Orders record page',
      area: 'app',
      published: false,
    });
    const definition = JSON.stringify(attributes.definition);
    expect(definition).toContain('"type":"kn.record-detail"');
    expect(definition).toContain('"collection":"orders"');
    expect(definition).toContain('"field":"subject"');
  });

  it('opens its own unassigned record page instead of making a second', async () => {
    const { router, requests } = renderBlock(RecordPageStart, PROPS, {
      api: api({
        'GET /api/ui-views': (request) =>
          list(
            request.query.get('filter[name][eq]') === 'tenant.record-page.orders'
              ? [view('tenant.record-page.orders', 'orders')]
              : [],
            '/api/ui-views',
          ),
      }),
    });
    await waitFor(() => expect(router.state.location.pathname).toBe('/views/tenant.record-page.orders/edit'));
    expect(requests.some((request) => request.method === 'POST')).toBe(false);
  });

  it('takes the next name when the first belongs to another view', async () => {
    const { router } = renderBlock(RecordPageStart, PROPS, {
      api: api({
        'GET /api/ui-views': (request) =>
          list(
            request.query.get('filter[name][eq]') === 'tenant.record-page.orders'
              ? [view('tenant.record-page.orders', 'invoices')]
              : [],
            '/api/ui-views',
          ),
      }),
    });
    await waitFor(() => expect(router.state.location.pathname).toBe('/views/tenant.record-page.orders-2/edit'));
  });

  it('says so and retries when the step fails', async () => {
    let fail = true;
    const { router, user } = renderBlock(RecordPageStart, PROPS, {
      api: api({
        'GET /api/ui-slot-assignments': () => (fail ? apiError(503, 'BUSY') : list([], '/api/ui-slot-assignments')),
      }),
    });
    expect(await screen.findByText('The record page could not be opened')).toBeVisible();
    fail = false;
    await user.click(screen.getByRole('button', { name: 'Retry' }));
    await waitFor(() => expect(router.state.location.pathname).toBe('/views/tenant.record-page.orders/edit'));
  });
});
