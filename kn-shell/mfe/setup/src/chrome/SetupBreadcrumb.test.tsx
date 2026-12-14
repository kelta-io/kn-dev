// `kn.setup-breadcrumb`'s home (kn-dev spec p9/13 R1): a hub the manifest does not list falls back
// to the first offered setup route, by category then sortOrder.
import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { list, SEED_CATEGORIES, SEED_ROUTES } from '../../../../src/testing/shell.tsx';
import { renderScreen } from '../testing.tsx';
import { setupHome } from './setupHome.ts';

const HUB = 'core.setup';
const API = { 'GET /api/collections': () => list([], '/api/collections', 0) };

function usersPage(rows: typeof SEED_ROUTES) {
  return renderScreen('/users', () => <p data-testid="users-page">Users</p>, {
    rows,
    system: { VIEW_SETUP: true, MANAGE_USERS: true, CUSTOMIZE_APPLICATION: true },
    api: API,
  });
}

describe('kn.setup-breadcrumb', () => {
  it('home falls back when the hub is not offered', async () => {
    // The hub offered: the crumb is the hub.
    const atRoot = usersPage(SEED_ROUTES);
    await screen.findByTestId('users-page');
    const rootNav = await screen.findByRole('navigation', { name: 'Breadcrumb' });
    const rootCrumb = await within(rootNav).findByRole('link', { name: 'Setup' });
    expect(rootCrumb).toHaveAttribute('href', '/acme-co/setup');
    atRoot.unmount();

    // Below the root the hub is not listed: home is the first offered setup route.
    const atNode = usersPage(SEED_ROUTES.filter((row) => row.name !== HUB));
    await screen.findByTestId('users-page');
    const nav = await screen.findByRole('navigation', { name: 'Breadcrumb' });
    const home = await within(nav).findByRole('link', { name: 'Collections' });
    expect(home).toHaveAttribute('href', '/acme-co/collections');
    expect(within(nav).queryByRole('link', { name: 'Setup' })).toBeNull();
    await atNode.user.click(home);
    await waitFor(() => expect(atNode.router.state.location.pathname).toBe('/acme-co/collections'));
  });

  it('orders the fallback by category, then sortOrder, and keeps a listed or empty home', () => {
    const rows = SEED_ROUTES.filter((row) => row.name !== HUB);
    expect(setupHome(HUB, { rows, setupCategories: SEED_CATEGORIES })).toBe('core.collections');
    const adminFirst = SEED_CATEGORIES.map((category) =>
      category.name === 'administration' ? { ...category, sortOrder: 1 } : category,
    );
    expect(setupHome(HUB, { rows, setupCategories: adminFirst })).toBe('core.users');
    expect(setupHome(HUB, { rows: SEED_ROUTES, setupCategories: SEED_CATEGORIES })).toBe(HUB);
    expect(setupHome('', { rows, setupCategories: SEED_CATEGORIES })).toBe('');
    // No offered setup route: the home stays as named (no link is drawn for it).
    expect(setupHome(HUB, { rows: [], setupCategories: SEED_CATEGORIES })).toBe(HUB);
  });
});
