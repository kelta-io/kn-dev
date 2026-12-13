import { screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import {
  ALL_SEED_PERMISSIONS,
  type ApiHandler,
  jsonApi,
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

  it('switch action shows only with several assignments', async () => {
    // kn-dev spec p9/02 C16, R27: the caller's live assignments with their node and profile names.
    const assignment = (id: string, node: string, profile: string) => ({
      type: 'org-assignments',
      id,
      attributes: { status: 'ACTIVE' },
      relationships: {
        orgNode: { data: { type: 'org-nodes', id: node } },
        profile: { data: { type: 'profiles', id: profile } },
      },
    });
    const included = [
      { type: 'org-nodes', id: 'n-root', attributes: { name: 'Acme Co', nodeType: 'root' } },
      { type: 'org-nodes', id: 'n-east', attributes: { name: 'East branch', nodeType: 'branch' } },
      { type: 'profiles', id: 'p-admin', attributes: { name: 'System Administrator' } },
      { type: 'profiles', id: 'p-mkt', attributes: { name: 'Marketing User' } },
    ];
    const answer =
      (data: readonly unknown[]): ApiHandler =>
      () =>
        jsonApi(200, { data, included });

    const one = renderShell('/app/home', {
      orgAssignmentId: 'a1',
      api: {
        'GET /api/collections': () => list([]),
        'GET /api/me/org-assignments': answer([assignment('a1', 'n-root', 'p-admin')]),
      },
    });
    await waitFor(() => expect(one.requests.some((r) => r.path === '/api/me/org-assignments')).toBe(true));
    await one.user.click(await screen.findByTestId('user-menu-button'));
    await screen.findByTestId('user-menu-sign-out');
    expect(screen.queryByTestId('assignment-a1')).toBeNull();
    one.unmount();

    const several = renderShell('/app/home', {
      orgAssignmentId: 'a1',
      api: {
        'GET /api/collections': () => list([]),
        'GET /api/me/org-assignments': answer([
          assignment('a1', 'n-root', 'p-admin'),
          assignment('a2', 'n-east', 'p-mkt'),
        ]),
      },
    });
    const read = await waitFor(() => {
      const found = several.requests.find((r) => r.path === '/api/me/org-assignments');
      expect(found).toBeDefined();
      return found;
    });
    expect(read?.query.get('include')).toBe('orgNode,profile');
    await several.user.click(await screen.findByTestId('user-menu-button'));
    const active = await screen.findByTestId('assignment-a1');
    expect(active).toHaveAttribute('aria-checked', 'true');
    expect(active).toHaveTextContent('Acme Co · System Administrator');
    const other = screen.getByTestId('assignment-a2');
    expect(other).toHaveAttribute('aria-checked', 'false');
    expect(other).toHaveTextContent('East branch · Marketing User');
    await several.user.click(other);
    await waitFor(() => expect(several.switchAssignment).toHaveBeenCalledWith('a2'));
  });

  it('a refused switch says so and changes nothing', async () => {
    const assignments = ['a1', 'a2'].map((id) => ({
      type: 'org-assignments',
      id,
      relationships: {
        orgNode: { data: { type: 'org-nodes', id: `n-${id}` } },
        profile: { data: { type: 'profiles', id: 'p' } },
      },
    }));
    const included = [
      { type: 'org-nodes', id: 'n-a1', attributes: { name: 'One' } },
      { type: 'org-nodes', id: 'n-a2', attributes: { name: 'Two' } },
      { type: 'profiles', id: 'p', attributes: { name: 'Marketing User' } },
    ];
    const view = renderShell('/app/home', {
      orgAssignmentId: 'a1',
      api: {
        'GET /api/collections': () => list([]),
        'GET /api/me/org-assignments': () => jsonApi(200, { data: assignments, included }),
      },
    });
    view.switchAssignment.mockResolvedValueOnce({ kind: 'invalid-target' });
    await view.user.click(await screen.findByTestId('user-menu-button'));
    await view.user.click(await screen.findByTestId('assignment-a2'));
    expect(await screen.findByText('You can no longer work there. Nothing changed.')).toBeVisible();
  });
});
