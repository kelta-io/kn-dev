import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { act } from 'react';
import { describe, expect, it } from 'vitest';
import type { UiRouteRow } from '../boot/loads.ts';
import { SLUG } from '../testing/fakes.ts';
import { type ApiRequest, jsonApi, list, renderShell } from '../testing/shell.tsx';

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
      rows: [row('x.all', '/x', { views: true, view: 'Mine' })],
    });
    await waitFor(() => expect(requests.some((request) => request.path === '/api/me/list-views')).toBe(true));
    expect(requests.some((request) => request.path === '/api/list-views')).toBe(true);
    // The pinned view is not among the (empty) lists: the list says so instead of guessing.
    expect(await screen.findByTestId('view-unavailable')).toBeVisible();
  });

  it('keeps the plain list without views: no saved view is read', async () => {
    const { requests } = renderShell('/x', { api: API, rows: [row('x.all', '/x', { views: 'yes' })] });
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
  ])('says the page is misconfigured for %s and reads no records', async (_name, params) => {
    const { requests } = renderShell('/x', { api: API, rows: [row('x.all', '/x', params)] });
    expect(await screen.findByTestId('misconfigured-page')).toBeVisible();
    expect(listed(requests)).toHaveLength(0);
  });

  it('sends no sort for a defaultSort the list cannot use', async () => {
    const { requests } = renderShell('/x', { api: API, rows: [row('x.all', '/x', { defaultSort: 'a,b' })] });
    await screen.findByTestId('data-table');
    expect(listed(requests).at(-1)?.query.has('sort')).toBe(false);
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
});
