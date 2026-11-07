import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { list, renderShell, SEED_ROUTES } from '../testing/shell.tsx';
import { search } from './results.ts';

const API = { 'GET /api/collections': () => list([]) };

describe('command palette', () => {
  it('opens on Ctrl+K, and Enter navigates by route name', async () => {
    const view = renderShell('/app/home', { api: API });
    await screen.findByTestId('user-menu-button');
    await view.user.keyboard('{Control>}k{/Control}');
    await view.user.type(await screen.findByTestId('palette-input'), 'setup');
    await screen.findByTestId('palette-option-core.setup');
    await view.user.keyboard('{Enter}');
    await waitFor(() => expect(view.router.state.location.pathname).toBe('/acme-co/setup'));
  });

  it('opens from the header button and follows the combobox pattern', async () => {
    const view = renderShell('/app/home', { api: API });
    await view.user.click(await screen.findByTestId('command-palette-button'));
    const input = await screen.findByTestId('palette-input');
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
});
