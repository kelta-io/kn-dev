import { screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import {
  ALL_SEED_PERMISSIONS,
  type ApiHandler,
  list,
  renderShell,
  SEED_CATEGORIES,
  SEED_ROUTES,
  seedMenus,
} from '../testing/shell.tsx';
import { THEME } from '../testing/theme.ts';

afterEach(() => {
  delete document.documentElement.dataset.theme;
});

async function openMenu(
  rows = SEED_ROUTES,
  settings: Readonly<Record<string, unknown>> = {},
  api: Readonly<Record<string, ApiHandler>> = {},
) {
  const view = renderShell('/app/home', {
    rows,
    settings,
    api: { 'GET /api/collections': () => list([]), ...api },
  });
  await view.user.click(await screen.findByTestId('user-menu-button'));
  await screen.findByTestId('user-menu-sign-out');
  return view;
}

describe('user menu', () => {
  it('offers Setup when the caller’s route table has core.setup (spec p2/09a R4)', async () => {
    const view = await openMenu();
    await view.user.click(screen.getByTestId('user-menu-setup'));
    await waitFor(() => expect(view.router.state.location.pathname).toBe('/acme-co/setup'));
  });

  it('offers no Setup when the server left core.setup out, whatever the caller holds', async () => {
    await openMenu(SEED_ROUTES.filter((row) => row.name !== 'core.setup'));
    expect(screen.queryByTestId('user-menu-setup')).toBeNull();
  });

  it('offers API tokens when its route exists and self-service is on (spec p2/01)', async () => {
    const view = await openMenu();
    await view.user.click(screen.getByTestId('user-menu-tokens'));
    await waitFor(() => expect(view.router.state.location.pathname).toBe('/acme-co/account/tokens'));
  });

  it.each([
    ['tokens', 'api-tokens-page'],
    ['apps', 'app-consents-page'],
    ['devices', 'device-sessions-page'],
    ['password', 'change-password-page'],
  ])('renders the %s account page inside the hierarchy frame', async (item, page) => {
    const rows = SEED_ROUTES.map((row) =>
      row.name === 'core.app.home'
        ? {
            ...row,
            target: {
              kind: 'component' as const,
              ref: 'kn.record-list',
              params: { collection: 'directory', view: 'customer-directory-tree' },
            },
          }
        : row,
    );
    const view = await openMenu(rows);
    await view.user.click(screen.getByTestId(`user-menu-${item}`));
    expect(await screen.findByTestId(page)).toBeVisible();
  });

  it('with self-service off, offers API tokens only to a caller who holds one', async () => {
    const off = { 'pat.self-service-enabled': false };
    await openMenu(SEED_ROUTES, off, { 'GET /api/me/tokens': () => list([]) });
    expect(screen.queryByTestId('user-menu-tokens')).toBeNull();
  });

  it('with self-service off, a caller who holds a token still reaches the page', async () => {
    const off = { 'pat.self-service-enabled': false };
    const token = { type: 'personal-access-tokens', id: 't1', attributes: { name: 'ci' } };
    const view = renderShell('/app/home', {
      settings: off,
      api: { 'GET /api/collections': () => list([]), 'GET /api/me/tokens': () => list([token]) },
    });
    await view.user.click(await screen.findByTestId('user-menu-button'));
    expect(await screen.findByTestId('user-menu-tokens')).toBeVisible();
  });

  it('offers no API tokens without the route', async () => {
    await openMenu(SEED_ROUTES.filter((row) => row.name !== 'core.account.tokens'));
    expect(screen.queryByTestId('user-menu-tokens')).toBeNull();
  });

  it('choosing a mode applies it at once and writes the caller’s own value (spec p2/23 R2)', async () => {
    const view = await openMenu();
    await view.user.click(screen.getByTestId('theme-mode-dark'));
    expect(document.documentElement.dataset.theme).toBe('dark');
    await waitFor(() => expect(view.ownValues.get('ui.theme.mode')?.value).toBe('dark'));
    await view.user.click(await screen.findByTestId('user-menu-button'));
    expect(await screen.findByTestId('theme-mode-dark')).toHaveAttribute('aria-checked', 'true');
    await view.user.click(screen.getByTestId('theme-mode-system'));
    expect(document.documentElement.dataset.theme).toBeUndefined();
    await waitFor(() => expect(view.ownValues.get('ui.theme.mode')?.value).toBe('system'));
  });

  it('the mode shown is the server value, else the theme default', async () => {
    renderShell('/app/home', {
      theme: { ...THEME, defaultMode: 'light' },
      api: { 'GET /api/collections': () => list([]) },
    });
    expect(document.documentElement.dataset.theme).toBe('light');
  });

  it('density offers compact, normal and comfortable and writes the choice (spec p2/23 R7)', async () => {
    const view = await openMenu(SEED_ROUTES, { 'ui.density': 'normal' });
    expect(screen.getByTestId('density-normal')).toHaveAttribute('aria-checked', 'true');
    expect(screen.getByTestId('density-compact')).toBeVisible();
    await view.user.click(screen.getByTestId('density-comfortable'));
    expect(document.documentElement.dataset.density).toBe('comfortable');
    await waitFor(() => expect(view.ownValues.get('ui.density')?.value).toBe('comfortable'));
  });

  it('a tenant that removes the theme and density rows removes the groups', async () => {
    const menus = seedMenus(SEED_ROUTES, SEED_CATEGORIES, ALL_SEED_PERMISSIONS).map((menu) =>
      menu.region === 'user'
        ? {
            ...menu,
            items: menu.items.filter((item) => item.action !== 'shell.theme-mode' && item.action !== 'shell.density'),
          }
        : menu,
    );
    const view = renderShell('/app/home', { menus, api: { 'GET /api/collections': () => list([]) } });
    await view.user.click(await screen.findByTestId('user-menu-button'));
    await screen.findByTestId('user-menu-sign-out');
    expect(screen.queryByTestId('theme-mode-dark')).toBeNull();
    expect(screen.queryByTestId('density-compact')).toBeNull();
  });
});
