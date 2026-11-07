import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { apiError, jsonApi, list } from '../../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../../testing.tsx';
import { SearchSettings } from './SearchSettings.tsx';

const renderSetup = (_path: string, options: Parameters<typeof renderBlock>[2]) =>
  renderBlock(SearchSettings, {}, options);

const JOB = '0190a000-0000-7000-8000-000000000301';

const index = (collection: string, indexed: number, reindex: string | null = null) => ({
  type: 'search-indexes',
  id: `id-${collection}`,
  attributes: {
    collection,
    indexableRecords: 1,
    indexedRecords: indexed,
    missingRecords: 1 - indexed,
    staleRecords: 0,
    orphanRecords: 0,
    failedRecords: 0,
    checkedAt: indexed === 0 ? null : '2026-11-07T03:00:00Z',
  },
  relationships: { reindex: { data: reindex === null ? null : { type: 'search-reindexes', id: reindex } } },
  links: { self: `/acme-co/api/admin/search-indexes/id-${collection}` },
});

const indexes = (data: unknown[], total: number) =>
  jsonApi(200, { data, links: { self: '/acme-co/api/admin/search-indexes' }, meta: { totalIndexed: total } });

const job = (state: string, collection: string | null = 'tickets') =>
  jsonApi(state === 'PENDING' ? 202 : 200, {
    data: {
      type: 'search-reindexes',
      id: JOB,
      attributes: {
        collection,
        state,
        indexed: state === 'DONE' ? 1 : 0,
        errorClass: null,
        createdAt: '2026-11-07T03:00:00Z',
        updatedAt: '2026-11-07T03:00:00Z',
        finishedAt: state === 'DONE' ? '2026-11-07T03:00:01Z' : null,
      },
      links: { self: `/acme-co/api/admin/search-reindexes/${JOB}` },
    },
  });

const COLLECTIONS = {
  'GET /api/collections': () =>
    list([{ type: 'collections', id: 'id-tickets', attributes: { name: 'tickets', displayName: 'Tickets' } }]),
};

describe('search settings', () => {
  it('shows the total and each collection’s counts', async () => {
    renderSetup('/setup/search', {
      api: { ...COLLECTIONS, 'GET /api/admin/search-indexes': () => indexes([index('tickets', 0)], 0) },
    });
    const row = await screen.findByRole('row', { name: /Tickets/ });
    expect(
      within(row)
        .getAllByRole('cell')
        .map((cell) => cell.textContent),
    ).toEqual(['Tickets tickets', '1', '0', '1', '0', '0', '0', 'Not yet', '', 'Reindex']);
    expect(screen.getByTestId('search-total-indexed')).toHaveTextContent('0 records indexed');
  });

  it('starts a collection’s reindex, follows it and reads the counts again when it is done', async () => {
    let polls = 0;
    let done = false;
    const view = renderSetup('/setup/search', {
      api: {
        ...COLLECTIONS,
        'GET /api/admin/search-indexes': () => indexes([index('tickets', done ? 1 : 0)], done ? 1 : 0),
        'POST /api/admin/search-reindexes': () => job('PENDING'),
        [`GET /api/admin/search-reindexes/${JOB}`]: () => {
          polls += 1;
          done = polls > 1;
          return job(done ? 'DONE' : 'RUNNING');
        },
      },
    });
    const row = await screen.findByRole('row', { name: /Tickets/ });
    await view.user.click(within(row).getByRole('button', { name: /reindex tickets/i }));
    expect(view.requests.find((r) => r.method === 'POST')?.body).toEqual({
      data: { type: 'search-reindexes', attributes: { collection: 'tickets' } },
    });
    await within(row).findByText(/pending|running/i);
    await waitFor(() => expect(within(row).getByText('Done')).toBeInTheDocument(), { timeout: 5_000 });
    await waitFor(() => expect(screen.getByTestId('search-total-indexed')).toHaveTextContent('1 record indexed'));
  });

  it('starts a reindex of every collection and shows a job already running', async () => {
    const view = renderSetup('/setup/search', {
      api: {
        ...COLLECTIONS,
        'GET /api/admin/search-indexes': () => indexes([index('tickets', 1, JOB)], 1),
        'POST /api/admin/search-reindexes': () => job('PENDING', null),
        [`GET /api/admin/search-reindexes/${JOB}`]: () => job('RUNNING'),
      },
    });
    const row = await screen.findByRole('row', { name: /Tickets/ });
    expect(await within(row).findByText('Running')).toBeInTheDocument();
    await view.user.click(screen.getByTestId('search-reindex-all'));
    expect(view.requests.find((r) => r.method === 'POST')?.body).toEqual({
      data: { type: 'search-reindexes', attributes: {} },
    });
    expect(await screen.findByTestId('search-job-state-all')).toBeInTheDocument();
  });

  it('shows an error when the status cannot be read', async () => {
    renderSetup('/setup/search', {
      api: { ...COLLECTIONS, 'GET /api/admin/search-indexes': () => apiError(403, 'FORBIDDEN') },
    });
    expect(await screen.findByRole('alert')).toBeInTheDocument();
  });
});
