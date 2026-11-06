import { screen, waitFor } from '@testing-library/react';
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
