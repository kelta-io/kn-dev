import type { UiMenuItems } from '@kn/sdk';
import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { list, renderShell, SEED_ROUTES } from '../testing/shell.tsx';
import { inArea, regionItems } from './menus.ts';

const API = { 'GET /api/collections': () => list([]) };
const row = (name: string, region: string, items: UiMenuItems, sortOrder = 0) => ({
  id: name,
  name,
  displayName: name,
  region,
  sortOrder,
  items,
});

describe('menus', () => {
  it('areas hide an item outside its area', () => {
    const items: UiMenuItems = [
      { key: 'a', route: 'x', areas: ['app'] },
      { key: 'b', route: 'y' },
      { key: 'g', label: 'G', children: [{ key: 'c', route: 'z', areas: ['app'] }] },
    ];
    expect(inArea(items, 'setup').map((item) => item.key)).toEqual(['b']);
    expect(inArea(items, 'app').map((item) => item.key)).toEqual(['a', 'b', 'g']);
  });

  it('a region with no usable row renders its last resort', () => {
    const has = () => true;
    expect(regionItems('app', undefined, 'app', has).map((item) => item.route)).toEqual(['core.app.home']);
    expect(regionItems('setup', [], 'setup', has).map((item) => item.route)).toEqual(['core.setup']);
    expect(regionItems('setup', [], 'setup', () => false)).toEqual([]);
    const noWayOut: UiMenuItems = [{ key: 'home', route: 'core.app.home' }];
    expect(regionItems('user', noWayOut, 'app', has).map((item) => item.action)).toEqual(['shell.sign-out']);
  });

  it('the app menu renders links and groups by key', async () => {
    const view = renderShell('/app/home', {
      api: API,
      menus: [
        row('default', 'app', [
          { key: 'home', label: 'Home', route: 'core.app.home' },
          { key: 'g', label: 'Group', children: [{ key: 'inner', label: 'Inner', route: 'core.app.home' }] },
        ]),
      ],
    });
    await view.user.click(await screen.findByRole('button', { name: 'Views' }));
    expect(await screen.findByTestId('nav-item-home')).toHaveAttribute('aria-current', 'page');
    const group = screen.getByTestId('nav-group-g');
    expect(group).toHaveAttribute('aria-expanded', 'true');
    await view.user.click(group);
    expect(group).toHaveAttribute('aria-expanded', 'false');
    await view.user.click(group);
    expect(screen.getByTestId('nav-item-inner')).toBeInTheDocument();
  });

  it('keeps a long list of views behind a single header control', async () => {
    const items = Array.from({ length: 20 }, (_, index) => ({
      key: `c${index}`,
      label: `Collection ${index}`,
      route: 'core.app.home',
    }));
    const view = renderShell('/app/home', { api: API, menus: [row('default', 'app', items)] });
    expect(screen.queryByTestId('nav-item-c19')).toBeNull();
    await view.user.click(await screen.findByRole('button', { name: 'Views' }));
    expect(await screen.findByTestId('nav-item-c19')).toBeInTheDocument();
    await view.user.keyboard('{Escape}');
    expect(screen.queryByTestId('nav-item-c19')).toBeNull();
  });

  it('a link carries its query to the URL', async () => {
    const view = renderShell('/app/home', {
      api: API,
      menus: [
        row('default', 'app', [
          { key: 'list', label: 'List', route: 'core.app.records', params: { collection: 'tasks' }, query: { a: '1' } },
        ]),
      ],
    });
    await view.user.click(await screen.findByRole('button', { name: 'Views' }));
    await view.user.click(await screen.findByTestId('nav-item-list'));
    await waitFor(() => expect(view.router.state.location.search).toBe('?a=1'));
    expect(view.router.state.location.pathname).toBe('/acme-co/app/o/tasks');
  });

  it('the switcher shows with two app menus and changes the nav', async () => {
    const view = renderShell('/app/home', {
      api: API,
      menus: [
        row('one', 'app', [{ key: 'first', label: 'First', route: 'core.app.home' }]),
        row('two', 'app', [{ key: 'second', label: 'Second', route: 'core.app.home' }], 1),
      ],
    });
    await view.user.click(await screen.findByTestId('menu-switcher'));
    await view.user.click(await screen.findByTestId('menu-switcher-two'));
    await view.user.click(await screen.findByRole('button', { name: 'Views' }));
    expect(await screen.findByTestId('nav-item-second')).toBeInTheDocument();
    expect(screen.queryByTestId('nav-item-first')).toBeNull();
    // The choice is the user's own value, so it follows the user to another session.
    await waitFor(() => expect(view.ownValues.get('ui.nav.menu')?.value).toBe('two'));
  });

  it('a choice replaces the user value already stored', async () => {
    const menus = [
      row('one', 'app', [{ key: 'first', label: 'First', route: 'core.app.home' }]),
      row('two', 'app', [{ key: 'second', label: 'Second', route: 'core.app.home' }], 1),
    ];
    const view = renderShell('/app/home', {
      api: API,
      menus,
      settings: { 'ui.nav.menu': 'two' },
      ownValues: { 'ui.nav.menu': 'two' },
    });
    const id = view.ownValues.get('ui.nav.menu')?.id;
    await view.user.click(await screen.findByTestId('menu-switcher'));
    await view.user.click(await screen.findByTestId('menu-switcher-one'));
    await view.user.click(await screen.findByRole('button', { name: 'Views' }));
    expect(await screen.findByTestId('nav-item-first')).toBeInTheDocument();
    await waitFor(() => expect(view.ownValues.get('ui.nav.menu')).toEqual({ id, value: 'one' }));
    expect(view.requests.some((r) => r.method === 'DELETE')).toBe(false);
  });

  it('a user value that names no visible menu is removed; a visible one stays', async () => {
    const menus = [
      row('one', 'app', [{ key: 'first', label: 'First', route: 'core.app.home' }]),
      row('two', 'app', [{ key: 'second', label: 'Second', route: 'core.app.home' }], 1),
    ];
    const stale = renderShell('/app/home', {
      api: API,
      menus,
      settings: { 'ui.nav.menu': 'gone' },
      ownValues: { 'ui.nav.menu': 'gone', 'ui.density': 'normal' },
    });
    const id = stale.ownValues.get('ui.nav.menu')?.id;
    await stale.user.click(await screen.findByRole('button', { name: 'Views' }));
    expect(await screen.findByTestId('nav-item-first')).toBeInTheDocument();
    await waitFor(() => expect(stale.ownValues.has('ui.nav.menu')).toBe(false));
    expect(stale.ownValues.get('ui.density')?.value).toBe('normal');
    expect(stale.requests.filter((r) => r.method === 'DELETE').map((r) => r.path)).toEqual([
      `/api/me/setting-values/${id}`,
    ]);
    stale.unmount();

    const kept = renderShell('/app/home', {
      api: API,
      menus,
      settings: { 'ui.nav.menu': 'two' },
      ownValues: { 'ui.nav.menu': 'two' },
    });
    await kept.user.click(await screen.findByRole('button', { name: 'Views' }));
    expect(await screen.findByTestId('nav-item-second')).toBeInTheDocument();
    expect(kept.requests.some((r) => r.path.startsWith('/api/me/setting-values'))).toBe(false);
    expect(kept.ownValues.get('ui.nav.menu')?.value).toBe('two');
  });

  it('a stale value that is not the user’s own (tenant or profile) deletes nothing', async () => {
    const menus = [row('one', 'app', [{ key: 'first', label: 'First', route: 'core.app.home' }])];
    const view = renderShell('/app/home', { api: API, menus, settings: { 'ui.nav.menu': 'gone' } });
    await view.user.click(await screen.findByRole('button', { name: 'Views' }));
    expect(await screen.findByTestId('nav-item-first')).toBeInTheDocument();
    await waitFor(() =>
      expect(view.requests.some((r) => r.method === 'GET' && r.path === '/api/me/setting-values')).toBe(true),
    );
    expect(view.requests.some((r) => r.method === 'DELETE')).toBe(false);
  });

  it('the active menu is the one ui.nav.menu names, and a stale value falls back to the first', async () => {
    const menus = [
      row('one', 'app', [{ key: 'first', label: 'First', route: 'core.app.home' }]),
      row('two', 'app', [{ key: 'second', label: 'Second', route: 'core.app.home' }], 1),
    ];
    const named = renderShell('/app/home', { api: API, menus, settings: { 'ui.nav.menu': 'two' } });
    await named.user.click(await screen.findByRole('button', { name: 'Views' }));
    expect(await screen.findByTestId('nav-item-second')).toBeInTheDocument();
    named.unmount();
    const fallback = renderShell('/app/home', { api: API, menus, settings: { 'ui.nav.menu': 'gone' } });
    await fallback.user.click(await screen.findByRole('button', { name: 'Views' }));
    expect(await screen.findByTestId('nav-item-first')).toBeInTheDocument();
  });

  it('shows no switcher with one app menu', async () => {
    renderShell('/app/home', { api: API, rows: SEED_ROUTES });
    await screen.findByTestId('user-menu-button');
    expect(screen.queryByTestId('menu-switcher')).toBeNull();
  });
});
