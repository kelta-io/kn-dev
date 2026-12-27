import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { collection, hit, hits } from '../search/testing.ts';
import { apiError, list, renderShell, SEED_ROUTES } from '../testing/shell.tsx';
import { search } from './results.ts';

const API = { 'GET /api/collections': () => list([]) };

describe('command palette', () => {
  it('opens on Ctrl+K, and Enter navigates by route name', async () => {
    const view = renderShell('/app/home', { api: API });
    await screen.findByTestId('user-menu-button');
    await view.user.keyboard('{Control>}k{/Control}');
    const input = await screen.findByTestId('palette-input');
    await waitFor(() => expect(input).toHaveFocus());
    await view.user.keyboard('setup');
    expect(input).toHaveValue('setup');
    await screen.findByTestId('palette-option-core.setup');
    await view.user.keyboard('{Enter}');
    await waitFor(() => expect(view.router.state.location.pathname).toBe('/acme-co/setup'));
  });

  it('opens from the header button and follows the combobox pattern', async () => {
    const view = renderShell('/app/home', { api: API });
    await view.user.click(await screen.findByTestId('command-palette-button'));
    const input = await screen.findByTestId('palette-input');
    await waitFor(() => expect(input).toHaveFocus());
    expect(input).toHaveAttribute('role', 'combobox');
    expect(screen.getByRole('listbox')).toBeInTheDocument();
    await view.user.keyboard('{ArrowDown}');
    expect(input.getAttribute('aria-activedescendant')).not.toBeNull();
  });

  it('searches only the caller’s routes, never one with a path parameter', () => {
    const routes = SEED_ROUTES.filter((row) => row.name !== 'core.users');
    const input = { routes, categories: [], menu: [], favorites: null };
    expect(search('users', input).flatMap((group) => group.options)).toEqual([]);
    const pages = search('', input).find((group) => group.source === 'pages')?.options ?? [];
    expect(pages.some((option) => option.route === 'core.app.record')).toBe(false);
  });

  it('groups results by source, favorites included', () => {
    const groups = search('acc', {
      routes: [],
      categories: [],
      menu: [{ key: 'list', label: 'Accounts', route: 'core.app.records', params: { collection: 'accounts' } }],
      favorites: {
        id: 'f',
        name: 'favorites',
        displayName: 'Favorites',
        region: null,
        sortOrder: 0,
        items: [{ key: 'one', label: 'Accounts', route: 'core.app.records', params: { collection: 'accounts' } }],
      },
    });
    expect(groups.map((group) => group.source)).toEqual(['menu', 'favorites']);
  });

  it('searches records after a pause, groups them by collection and opens one', async () => {
    const view = renderShell('/app/home', {
      api: {
        'GET /api/collections': () => list([collection('tickets', 'Tickets')]),
        'GET /api/_search': () => hits([hit('tickets', 't1', 'Printer offline')]),
      },
    });
    await screen.findByTestId('user-menu-button');
    await view.user.keyboard('{Control>}k{/Control}');
    await view.user.type(await screen.findByRole('combobox'), 'printer');
    const group = await screen.findByRole('group', { name: 'Tickets' });
    expect(view.requests.filter((r) => r.path === '/api/_search')).toHaveLength(1);
    expect(view.requests.find((r) => r.path === '/api/_search')?.query.get('filter[text]')).toBe('printer');
    expect(screen.getByRole('link', { name: /all results/i })).toHaveAttribute('href', '/acme-co/app/search?q=printer');
    await view.user.click(within(group).getByRole('option', { name: 'Printer offline' }));
    await waitFor(() => expect(view.router.state.location.pathname).toBe('/acme-co/app/o/tickets/t1'));
  });

  it('opens the results page from its link', async () => {
    const view = renderShell('/app/home', {
      api: { ...API, 'GET /api/_search': () => hits([]) },
    });
    await view.user.click(await screen.findByTestId('command-palette-button'));
    await view.user.type(await screen.findByRole('combobox'), 'printer');
    await view.user.click(await screen.findByRole('link', { name: /all results/i }));
    await waitFor(() => expect(view.router.state.location.pathname).toBe('/acme-co/app/search'));
    expect(view.router.state.location.search).toBe('?q=printer');
  });

  it('a failed record search shows an error line, not "nothing found"', async () => {
    const view = renderShell('/app/home', {
      api: { ...API, 'GET /api/_search': () => apiError(503, 'DATABASE_BUSY') },
    });
    await view.user.click(await screen.findByTestId('command-palette-button'));
    await view.user.type(await screen.findByRole('combobox'), 'zzqx');
    const dialog = screen.getByRole('dialog');
    expect(await within(dialog).findByRole('alert')).toBeInTheDocument();
    expect(within(dialog).queryByText('Nothing found')).toBeNull();
  });
});
