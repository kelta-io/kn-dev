import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiRequest, jsonApi } from '../../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../../testing.tsx';
import { CollectionCards } from './CollectionCards.tsx';

const renderShell = (_path: string, options: Parameters<typeof renderBlock>[2]) =>
  renderBlock(CollectionCards, { recordsRoute: 'records.page' }, options);

const PAGE_SIZE = 2;

/**
 * `GET /api/collections` over `names`, two per page, answering both paging forms: by
 * `page[number]` and by `filter[name][gt]`. `between` runs before each answer, so the list can
 * change between two pages as it does while other clients define or delete collections.
 */
function collections(names: string[], between: (call: number) => void) {
  let call = 0;
  return (request: ApiRequest): Response => {
    between(call);
    call += 1;
    const sorted = [...names].sort();
    const after = request.query.get('filter[name][gt]');
    const number = Number(request.query.get('page[number]') ?? '1');
    const from = after === null ? (number - 1) * PAGE_SIZE : sorted.findIndex((name) => name > after);
    const rows = from < 0 ? [] : sorted.slice(from, from + PAGE_SIZE);
    const more = from >= 0 && from + PAGE_SIZE < sorted.length;
    return jsonApi(200, {
      data: rows.map((name) => ({ type: 'collections', id: `id-${name}`, attributes: { name, displayName: name } })),
      links: { next: more ? `/acme-co/api/collections?page[number]=${number + 1}&page[size]=${PAGE_SIZE}` : null },
    });
  };
}

const cardNames = () =>
  screen.getAllByTestId(/^collection-card-/).map((card) => card.querySelector('.font-mono')?.textContent);

describe('kn.collection-cards', () => {
  it('lists every collection once while others are defined and deleted between pages', async () => {
    const names = ['b_orders', 'd_notes', 'f_tasks', 'h_users', 'j_items'];
    const { requests } = renderShell('/resources', {
      api: {
        'GET /api/collections': collections(names, (call) => {
          if (call === 1) {
            names.push('a_new'); // defined before the page boundary: offset paging reads d_notes twice
          }
          if (call === 2) {
            names.splice(names.indexOf('b_orders'), 1); // deleted: offset paging would skip h_users
          }
        }),
      },
    });
    await screen.findByTestId('collections-grid');
    expect(cardNames()).toEqual(['b_orders', 'd_notes', 'f_tasks', 'h_users', 'j_items']);
    const reads = requests.filter((r) => r.path === '/api/collections');
    expect(reads.map((r) => r.query.get('sort'))).toEqual(['name', 'name', 'name']);
    expect(reads.map((r) => r.query.get('filter[name][gt]'))).toEqual([null, 'd_notes', 'h_users']);
    expect(reads.every((r) => r.query.get('page[number]') === null)).toBe(true);
  });

  it('search shows exactly the matching collections, each once', async () => {
    const names = ['acc_c_0001', 'acc_c_0002', 'acc_c_0003', 'other'];
    const { user } = renderShell('/resources', {
      api: {
        'GET /api/collections': collections(names, (call) => {
          if (call === 1) {
            names.push('acc_a_0000');
          }
        }),
      },
    });
    await screen.findByTestId('collections-grid');
    await user.type(screen.getByTestId('collection-search'), 'acc_c_0002');
    await waitFor(() => expect(cardNames()).toEqual(['acc_c_0002']));
    expect(screen.getByTestId('results-count')).toHaveTextContent('1');
  });
});
