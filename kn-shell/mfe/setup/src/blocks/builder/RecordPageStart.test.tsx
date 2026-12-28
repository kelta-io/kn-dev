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

const template = (name: string, kind: 'view' | 'detail.page') => ({
  type: 'ui-view-templates',
  id: name,
  attributes: {
    name,
    label: 'One block',
    description: null,
    kind,
    sortOrder: 1,
    active: true,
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
          props: { collection: { $fill: 'collection' }, id: { $route: 'id' } },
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
    'GET /api/ui-view-templates': () => list([], '/api/ui-view-templates'),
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

  // Spec p8/38 R13: a page some profiles have is theirs, so everyone's starts apart from it.
  it('profile rows alone start the page for everyone', async () => {
    const { router, requests } = renderBlock(RecordPageStart, PROPS, {
      api: api({
        'GET /api/ui-slot-assignments': () =>
          list(
            [
              {
                type: 'ui-slot-assignments',
                id: 'a0',
                attributes: {
                  name: 'tenant.record-page.orders.sales',
                  slot: 'detail.page',
                  area: 'app',
                  collection: 'orders',
                  profile: 'Sales',
                  active: true,
                  target: { kind: 'view', ref: 'tenant.record-page.orders' },
                },
              },
            ],
            '/api/ui-slot-assignments',
          ),
        'GET /api/ui-views': (request) =>
          list(
            request.query.get('filter[name][eq]') === 'tenant.record-page.orders'
              ? [view('tenant.record-page.orders', 'orders')]
              : [],
            '/api/ui-views',
          ),
      }),
    });
    await waitFor(() => expect(router.state.location.pathname).toBe('/views/tenant.record-page.orders-2/edit'));
    const created = requests.filter((request) => request.method === 'POST');
    expect(created.map((request) => request.path)).toEqual(['/api/ui-views']);
  });

  // Spec p8/38 C3: the step is the app's page, whatever the setup area shows.
  describe('with rows in the two areas', () => {
    const assignment = (id: string, area: 'app' | 'setup', ref: string) => ({
      type: 'ui-slot-assignments',
      id,
      attributes: {
        name: `tenant.${id}`,
        slot: 'detail.page',
        area,
        collection: 'orders',
        profile: null,
        active: true,
        target: { kind: 'view', ref },
      },
    });
    const stored =
      (rows: readonly ReturnType<typeof assignment>[]): ApiHandler =>
      (request) =>
        list(
          rows.filter((row) =>
            (['slot', 'area', 'collection'] as const).every((key) => {
              const wanted = request.query.get(`filter[${key}][eq]`);
              return wanted === null || wanted === row.attributes[key];
            }),
          ),
          '/api/ui-slot-assignments',
        );
    const SETUP_ROW = assignment('s0', 'setup', 'core.orders-page');

    it('starts a new page when only the setup area has one', async () => {
      const { router } = renderBlock(RecordPageStart, PROPS, {
        api: api({ 'GET /api/ui-slot-assignments': stored([SETUP_ROW]) }),
      });
      await waitFor(() => expect(router.state.location.pathname).toBe('/views/tenant.record-page.orders/edit'));
    });

    it("opens the app's page, not setup's", async () => {
      const { router } = renderBlock(RecordPageStart, PROPS, {
        api: api({
          'GET /api/ui-slot-assignments': stored([SETUP_ROW, assignment('a0', 'app', 'tenant.orders-page')]),
        }),
      });
      await waitFor(() => expect(router.state.location.pathname).toBe('/views/tenant.orders-page/edit'));
    });

    it("starts a form from the generated page, not setup's", async () => {
      const { requests } = renderBlock(
        RecordPageStart,
        { ...PROPS, slot: 'form.page' },
        { api: api({ 'GET /api/ui-slot-assignments': stored([SETUP_ROW]) }) },
      );
      await waitFor(() => expect(requests.some((request) => request.method === 'POST')).toBe(true));
      expect(requests.some((request) => request.query.get('filter[name][eq]') === 'core.orders-page')).toBe(false);
    });

    it('leaves a setup view that holds its name alone', async () => {
      const setupView = view('tenant.record-page.orders', 'orders');
      const { router } = renderBlock(RecordPageStart, PROPS, {
        api: api({
          'GET /api/ui-views': (request) =>
            list(
              request.query.get('filter[name][eq]') === 'tenant.record-page.orders'
                ? [{ ...setupView, attributes: { ...setupView.attributes, area: 'setup' } }]
                : [],
              '/api/ui-views',
            ),
        }),
      });
      await waitFor(() => expect(router.state.location.pathname).toBe('/views/tenant.record-page.orders-2/edit'));
    });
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

  // kn-dev spec p8/33 R13, R14.
  it('asks when there is a record page template, with Generated preselected', async () => {
    const { router, requests, user } = renderBlock(RecordPageStart, PROPS, {
      api: api({
        'GET /api/ui-view-templates': () => list([template('tenant.one', 'detail.page')], '/api/ui-view-templates'),
      }),
    });
    expect(await screen.findByTestId('template-builtin')).toBeChecked();
    expect(requests.some((request) => request.method === 'POST')).toBe(false);
    const read = requests.find((request) => request.path === '/api/ui-view-templates');
    expect(read?.query.get('filter[kind][eq]')).toBe('detail.page');
    expect(read?.query.get('filter[active][eq]')).toBe('true');
    await user.click(screen.getByTestId('template-tenant.one'));
    await user.click(screen.getByRole('button', { name: 'Create record page' }));
    await waitFor(() => expect(router.state.location.pathname).toBe('/views/tenant.record-page.orders/edit'));
    const attributes = attributesOf(requests.find((request) => request.method === 'POST')) as Record<string, unknown>;
    expect(JSON.stringify(attributes.definition)).toContain('"id":"record"');
    expect(JSON.stringify(attributes.definition)).not.toContain('$fill');
  });

  it('shows the server diagnostic when the create fails, and creates nothing else', async () => {
    const { user, router } = renderBlock(RecordPageStart, PROPS, {
      api: api({
        'GET /api/ui-view-templates': () => list([template('tenant.one', 'detail.page')], '/api/ui-view-templates'),
        'POST /api/ui-views': () => apiError(422, 'VIEW_INVALID', 'No renderer draws this block'),
      }),
    });
    await user.click(await screen.findByTestId('template-tenant.one'));
    const before = router.state.location.pathname;
    await user.click(screen.getByRole('button', { name: 'Create record page' }));
    expect(await screen.findByText('No renderer draws this block')).toBeVisible();
    expect(router.state.location.pathname).toBe(before);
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
