import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { act } from 'react';
import { describe, expect, it, vi } from 'vitest';
import type { UiRouteRow } from '../boot/loads.ts';
import { SLUG } from '../testing/fakes.ts';
import { type ApiRequest, jsonApi, list, renderShell } from '../testing/shell.tsx';
import type { HierarchySelection } from './hierarchySelection.ts';

// The app tree's selection a scoped list reads; null everywhere but the scoped case.
const tree = vi.hoisted(() => ({ selection: null as HierarchySelection | null }));
vi.mock('./hierarchySelection.ts', async (original) => ({
  ...(await original<typeof import('./hierarchySelection.ts')>()),
  useHierarchySelection: () => tree.selection,
}));

const SCHEMA = {
  name: 'events',
  displayName: 'Events',
  displayField: 'kind',
  fields: [
    { name: 'kind', type: 'STRING' },
    { name: 'category', type: 'STRING' },
    { name: 'at', type: 'DATETIME' },
  ],
};

const ROUTES = { list: 'x.all', detail: 'x.one' };

function row(name: string, path: string, params: Readonly<Record<string, unknown>>): UiRouteRow {
  return {
    id: name,
    name,
    path,
    area: 'app',
    chrome: 'app',
    target: { kind: 'component', ref: 'kn.record-list', params: { collection: 'events', routes: ROUTES, ...params } },
    title: name,
    description: null,
    icon: null,
    permissions: [],
    setupCategory: null,
    enabled: true,
    sortOrder: 0,
  };
}

const API = {
  'GET /api/field-types': () => list([], '/api/field-types'),
  'GET /api/collection-definitions/events': () =>
    jsonApi(200, {
      data: {
        type: 'collection-definitions',
        id: 'events',
        attributes: SCHEMA,
        links: { self: `/${SLUG}/api/collection-definitions/events` },
      },
    }),
  'GET /api/events': () =>
    list(
      [
        {
          type: 'events',
          id: 'e1',
          attributes: { kind: 'one', category: 'a', at: '2026-11-01T00:00:00Z' },
          links: { self: `/${SLUG}/api/events/e1` },
        },
      ],
      '/api/events',
    ),
};

const listed = (requests: readonly ApiRequest[]): readonly ApiRequest[] =>
  requests.filter((request) => request.path === '/api/events');

describe('RecordListPage', () => {
  it("hands the row's defaultSort, fixedFilters and title to the list", async () => {
    const { requests } = renderShell('/x', {
      api: API,
      rows: [
        row('x.all', '/x', {
          defaultSort: '-at',
          fixedFilters: [{ field: 'category', op: 'eq', value: 'a' }],
          title: 'Only a',
        }),
      ],
    });
    expect(await screen.findByRole('heading', { level: 1, name: 'Only a' })).toBeVisible();
    await screen.findByTestId('data-table');
    const query = listed(requests).at(-1)?.query;
    expect(query?.get('sort')).toBe('-at');
    expect(query?.get('filter[category][eq]')).toBe('a');
    expect(screen.queryByTestId('filter-category')).not.toBeInTheDocument();
  });

  it('the list opens the component target; scoped adds its filter', async () => {
    tree.selection = {
      tree: 'library',
      levels: [
        { key: 'folder', collection: 'folders', label: 'name' },
        { key: 'event', collection: 'events', parent: { level: 'folder', field: 'kind' }, label: 'kind' },
      ],
      selected: { level: 'folder', collection: 'folders', id: 'f2', ids: ['f2'], partial: false },
    };
    try {
      const { requests } = renderShell('/x', {
        api: API,
        rows: [
          row('x.all', '/x', {
            hierarchy: 'scoped',
            defaultSort: 'kind',
            fixedFilters: [{ field: 'category', op: 'eq', value: 'a' }],
          }),
        ],
      });
      await screen.findByTestId('data-table');
      const query = listed(requests).at(-1)?.query;
      // The row's params are the block's props, the row's filter stays and the branch's is added.
      expect(query?.get('sort')).toBe('kind');
      expect(query?.get('filter[category][eq]')).toBe('a');
      expect(query?.get('filter[kind][eq]')).toBe('f2');
    } finally {
      tree.selection = null;
    }
  });

  it('a core failure shows retry', async () => {
    let failing = true;
    const definition = API['GET /api/collection-definitions/events'];
    renderShell('/x', {
      api: {
        ...API,
        'GET /api/collection-definitions/events': () => (failing ? jsonApi(500, { errors: [] }) : definition()),
      },
      rows: [row('x.all', '/x', {})],
    });
    const retry = await screen.findByRole('button', { name: 'Retry' });
    failing = false;
    await userEvent.setup().click(retry);
    expect(await screen.findByTestId('data-table')).toBeVisible();
  });

  it("hands the row's views and view to the list (spec p2/28)", async () => {
    const definition = () =>
      jsonApi(200, {
        data: {
          type: 'collection-definitions',
          id: 'events',
          attributes: SCHEMA,
          relationships: { collection: { data: { type: 'collections', id: 'c-events' } } },
          links: { self: `/${SLUG}/api/collection-definitions/events` },
        },
      });
    const { requests } = renderShell('/x', {
      api: {
        ...API,
        'GET /api/collection-definitions/events': definition,
        'GET /api/list-views': () => list([], '/api/list-views'),
        'GET /api/me/list-views': () => list([], '/api/me/list-views'),
      },
      rows: [row('x.all', '/x', { views: true, view: 'mine' })],
    });
    await waitFor(() => expect(requests.some((request) => request.path === '/api/me/list-views')).toBe(true));
    expect(requests.some((request) => request.path === '/api/list-views')).toBe(true);
    // The pinned view is not among the (empty) lists: the list says so instead of guessing.
    expect(await screen.findByTestId('view-unavailable')).toBeVisible();
  });

  it('keeps the plain list without views: no saved view is read', async () => {
    const { requests } = renderShell('/x', { api: API, rows: [row('x.all', '/x', { views: false })] });
    await screen.findByTestId('data-table');
    expect(requests.some((request) => request.path.endsWith('/list-views'))).toBe(false);
  });

  it('keeps the h1 of a row without a title param: the collection, not the row', async () => {
    renderShell('/x', { api: API, rows: [row('x.all', '/x', {})] });
    expect(await screen.findByRole('heading', { level: 1, name: 'Events' })).toBeVisible();
  });

  it.each([
    ['fixedFilters that are not a list', { fixedFilters: { field: 'a', op: 'eq', value: 'b' } }],
    ['one entry of fixedFilters that does not fit', { fixedFilters: [{ field: 'a', op: 'eq' }] }],
    ['a defaultSort of two fields', { defaultSort: 'a,b' }],
    ['views that is not a boolean', { views: 'yes' }],
  ])('refuses the list for %s and reads no records (kn-dev spec p8/34 C5)', async (_name, params) => {
    const { requests } = renderShell('/x', { api: API, rows: [row('x.all', '/x', params)] });
    expect(await screen.findByTestId('view-node-page-error')).toBeVisible();
    expect(listed(requests)).toHaveLength(0);
  });

  it('takes the next row whole when two rows list one collection', async () => {
    const { requests, router } = renderShell('/x', {
      api: API,
      rows: [
        row('x.all', '/x', { defaultSort: '-at' }),
        row('x.some', '/y', { defaultSort: 'kind', fixedFilters: [{ field: 'category', op: 'eq', value: 'a' }] }),
      ],
    });
    await screen.findByTestId('data-table');
    expect(listed(requests).at(-1)?.query.get('filter[category][eq]')).toBeNull();
    await act(() => router.navigate('/y'));
    await waitFor(() => expect(listed(requests).at(-1)?.query.get('sort')).toBe('kind'));
    expect(listed(requests).at(-1)?.query.get('filter[category][eq]')).toBe('a');
  });
});

describe('RecordFormPage', () => {
  it("starts a create from the URL's values (kn-dev spec p8/23 R12)", async () => {
    const listRow = row('x.new', '/x/new', {});
    const target = {
      kind: 'component' as const,
      ref: 'kn.record-form',
      params: { collection: 'events', routes: ROUTES },
    };
    renderShell(`/x/new?values=${encodeURIComponent(JSON.stringify({ kind: 'from the link' }))}`, {
      api: API,
      rows: [{ ...listRow, target }],
    });
    expect(await screen.findByTestId('field-kind')).toHaveValue('from the link');
  });

  it("goes back to the record the URL's returnTo names after a create", async () => {
    const newRow = {
      ...row('x.new', '/x/new', {}),
      target: { kind: 'component' as const, ref: 'kn.record-form', params: { collection: 'events', routes: ROUTES } },
    };
    const oneRow = { ...row('x.one', '/x/:collection/:id', {}), target: newRow.target };
    const query = new URLSearchParams({
      values: JSON.stringify({ kind: 'from the link' }),
      returnTo: JSON.stringify({ collection: 'venues', id: 'v1' }),
    });
    const { router } = renderShell(`/x/new?${query}`, {
      api: {
        ...API,
        'POST /api/events': () => jsonApi(201, { data: { type: 'events', id: 'e2', attributes: {} } }),
      },
      rows: [newRow, oneRow],
    });
    await userEvent.setup().click(await screen.findByTestId('save-button'));
    await waitFor(() => expect(router.state.location.pathname).toBe(`/${SLUG}/x/venues/v1`));
  });

  it('a create with onCreate opens the component target', async () => {
    const newRow = {
      ...row('x.new', '/x/new', {}),
      target: { kind: 'component' as const, ref: 'kn.record-form', params: { collection: 'events', routes: ROUTES } },
    };
    const definition = (name: string, attributes: Readonly<Record<string, unknown>>) => () =>
      jsonApi(200, {
        data: {
          type: 'collection-definitions',
          id: name,
          attributes,
          links: { self: `/${SLUG}/api/collection-definitions/${name}` },
        },
      });
    const allowed = { canCreate: true, canRead: true, canEdit: true, canDelete: true };
    const { requests } = renderShell(`/x/new?values=${encodeURIComponent(JSON.stringify({ kind: 'from the link' }))}`, {
      rows: [newRow],
      objectPermissions: { events: allowed, lines: allowed },
      api: {
        ...API,
        'GET /api/collection-definitions/events': definition('events', {
          ...SCHEMA,
          relatedLists: [{ collection: 'lines', field: 'event', onCreate: true, edit: { create: true } }],
        }),
        'GET /api/collection-definitions/lines': definition('lines', {
          name: 'lines',
          displayName: 'Lines',
          fields: [
            { name: 'note', type: 'STRING' },
            {
              name: 'event',
              type: 'LOOKUP',
              reference: { target: 'events', targetField: 'id', relationshipType: 'MASTER_DETAIL' },
            },
          ],
        }),
      },
    });
    expect(await screen.findByTestId('related-add')).toBeInTheDocument();
    // The URL's values reach the core's form; nothing of the lines is read.
    expect(screen.getByTestId('field-kind')).toHaveValue('from the link');
    expect(screen.getByTestId('view-node-page')).toBeInTheDocument();
    expect(requests.filter((request) => request.path === '/api/lines')).toEqual([]);
  });

  it.each([
    ['create', '/x/new', '/x/new', {}, '0'],
    ['edit', '/x/:id/edit', '/x/e1/edit', { id: { $route: 'id' } }, '6'],
  ])('a derived field follows the live values on %s (kn-dev spec p8/16 R19)', async (_mode, path, at, id, start) => {
    const formRow = {
      ...row('x.form', path, {}),
      target: {
        kind: 'component' as const,
        ref: 'kn.record-form',
        params: { collection: 'events', routes: ROUTES, ...id },
      },
    };
    const allowed = { canCreate: true, canRead: true, canEdit: true, canDelete: true };
    renderShell(at, {
      rows: [formRow],
      objectPermissions: { events: allowed },
      api: {
        ...API,
        'GET /api/field-types': () =>
          list(
            [
              {
                type: 'field-types',
                id: 'DOUBLE',
                attributes: { key: 'DOUBLE', renderer: 'number', storageType: 'float', companions: [] },
                links: { self: `/${SLUG}/api/field-types/DOUBLE` },
              },
            ],
            '/api/field-types',
          ),
        'GET /api/collection-definitions/events': () =>
          jsonApi(200, {
            data: {
              type: 'collection-definitions',
              id: 'events',
              attributes: {
                ...SCHEMA,
                formulaTimeZone: 'UTC',
                fields: [
                  ...SCHEMA.fields,
                  { name: 'quantity', type: 'DOUBLE' },
                  { name: 'total', type: 'DOUBLE', readOnly: true, derive: { expression: 'quantity * 3' } },
                ],
              },
              links: { self: `/${SLUG}/api/collection-definitions/events` },
            },
          }),
        'GET /api/events/e1': () =>
          jsonApi(200, {
            data: { type: 'events', id: 'e1', attributes: { kind: 'one', quantity: 2, total: 6 } },
          }),
      },
    });
    const total = await screen.findByTestId('field-total');
    expect(total).toHaveValue(start);
    const quantity = screen.getByTestId('field-quantity');
    const user = userEvent.setup();
    await user.clear(quantity);
    await user.type(quantity, '5');
    await waitFor(() => expect(screen.getByTestId('field-total')).toHaveValue('15'));
  });

  it.each([
    ['create', '/x/new', '/x/new', {}, ''],
    ['edit', '/x/:id/edit', '/x/e1/edit', { id: { $route: 'id' } }, 'EUR'],
  ])(
    'a form with a derived field lists every currency on %s (kn-dev spec p10/03 R35)',
    async (_mode, path, at, id, start) => {
      const formRow = {
        ...row('x.form', path, {}),
        target: {
          kind: 'component' as const,
          ref: 'kn.record-form',
          params: { collection: 'events', routes: ROUTES, ...id },
        },
      };
      const allowed = { canCreate: true, canRead: true, canEdit: true, canDelete: true };
      const type = (key: string, renderer: string, storageType: string) => ({
        type: 'field-types',
        id: key,
        attributes: { key, renderer, storageType, companions: [] },
        links: { self: `/${SLUG}/api/field-types/${key}` },
      });
      const currency = (code: string, exponent: number) => ({
        type: 'currencies',
        id: code,
        attributes: { code, exponent, name: code, symbol: code, active: true },
        links: { self: `/${SLUG}/api/currencies/${code}` },
      });
      renderShell(at, {
        rows: [formRow],
        objectPermissions: { events: allowed },
        api: {
          ...API,
          'GET /api/currencies': () => list([currency('EUR', 2), currency('JPY', 0)], '/api/currencies'),
          'GET /api/field-types': () =>
            list([type('DOUBLE', 'number', 'float'), type('MONEY', 'money', 'money')], '/api/field-types'),
          'GET /api/collection-definitions/events': () =>
            jsonApi(200, {
              data: {
                type: 'collection-definitions',
                id: 'events',
                attributes: {
                  ...SCHEMA,
                  formulaTimeZone: 'UTC',
                  fields: [
                    ...SCHEMA.fields,
                    { name: 'price', type: 'MONEY', money: { currency: { mode: 'variable' } } },
                    { name: 'quantity', type: 'DOUBLE' },
                    { name: 'total', type: 'DOUBLE', readOnly: true, derive: { expression: 'quantity * 3' } },
                  ],
                },
                links: { self: `/${SLUG}/api/collection-definitions/events` },
              },
            }),
          'GET /api/events/e1': () =>
            jsonApi(200, {
              data: {
                type: 'events',
                id: 'e1',
                attributes: { kind: 'one', price: { amount: '5.00', currency: 'EUR' }, quantity: 2, total: 6 },
              },
            }),
        },
      });
      const picker = await screen.findByTestId('field-price-currency');
      expect(picker).toHaveValue(start);
      await waitFor(() => expect(picker.querySelector('option[value="JPY"]')).not.toBeNull());
      await userEvent.setup().selectOptions(picker, 'JPY');
      expect(screen.getByTestId('field-price-currency')).toHaveValue('JPY');
    },
  );
});
