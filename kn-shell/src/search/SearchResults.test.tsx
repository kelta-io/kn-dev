import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { apiError, list, renderShell } from '../testing/shell.tsx';
import { collection, hit, hits } from './testing.ts';

const COLLECTIONS = {
  'GET /api/collections': () => list([collection('tickets', 'Tickets'), collection('accounts', 'Accounts')]),
};

describe('search results page', () => {
  it('searches q on load and groups hits by collection, each opening its record', async () => {
    const view = renderShell('/app/search?q=printer', {
      api: {
        ...COLLECTIONS,
        'GET /api/_search': () =>
          hits([
            hit('tickets', 't1', 'Printer offline'),
            hit('accounts', 'a1', 'Printer Co'),
            hit('tickets', 't2', 'Printer jam'),
          ]),
      },
    });
    const tickets = await screen.findByRole('region', { name: 'Tickets' });
    expect(
      within(tickets)
        .getAllByRole('link')
        .map((link) => link.textContent),
    ).toEqual(['Printer offline', 'Printer jam']);
    expect(screen.getByRole('region', { name: 'Accounts' })).toBeInTheDocument();
    expect(view.requests.find((r) => r.path === '/api/_search')?.query.get('filter[text]')).toBe('printer');
    expect(within(tickets).getByRole('link', { name: 'Printer offline' })).toHaveAttribute(
      'href',
      '/acme-co/app/o/tickets/t1',
    );
  });

  it('searches again after typing and keeps the text in the URL', async () => {
    const view = renderShell('/app/search?q=printer', {
      api: {
        ...COLLECTIONS,
        'GET /api/_search': (request) =>
          hits(
            request.query.get('filter[text]') === 'jam'
              ? [hit('tickets', 't2', 'Printer jam')]
              : [hit('tickets', 't1', 'Printer offline')],
          ),
      },
    });
    await screen.findByRole('link', { name: 'Printer offline' });
    const box = screen.getByRole('searchbox');
    await view.user.clear(box);
    await view.user.type(box, 'jam');
    await screen.findByRole('link', { name: 'Printer jam' });
    expect(screen.queryByRole('link', { name: 'Printer offline' })).toBeNull();
    await waitFor(() => expect(view.router.state.location.search).toBe('?q=jam'));
  });

  it('says when nothing was found', async () => {
    renderShell('/app/search?q=zzz', { api: { ...COLLECTIONS, 'GET /api/_search': () => hits([]) } });
    expect(await screen.findByTestId('search-empty')).toBeInTheDocument();
  });

  it('a failed search is an alert, never "no results"', async () => {
    renderShell('/app/search?q=printer', {
      api: { ...COLLECTIONS, 'GET /api/_search': () => apiError(503, 'DATABASE_BUSY') },
    });
    expect(await screen.findByRole('alert')).toBeInTheDocument();
    expect(screen.queryByText(/no results/i)).toBeNull();
  });
});
