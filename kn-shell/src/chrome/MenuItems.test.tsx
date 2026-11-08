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
    expect(await screen.findByTestId('nav-item-home')).toHaveAttribute('aria-current', 'page');
    const group = screen.getByTestId('nav-group-g');
    expect(group).toHaveAttribute('aria-expanded', 'false');
    await view.user.click(group);
    expect(screen.getByTestId('nav-item-inner')).toBeInTheDocument();
  });

  it('the bar wraps its links instead of running them under the controls beside it', async () => {
    const items = Array.from({ length: 20 }, (_, index) => ({
      key: `c${index}`,
      label: `Collection ${index}`,
      route: 'core.app.home',
    }));
    renderShell('/app/home', { api: API, menus: [row('default', 'app', items)] });
    expect(await screen.findByTestId('nav-item-c19')).toBeInTheDocument();
    expect(screen.getByTestId('nav-list-bar')).toHaveClass('flex-wrap');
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
    expect(await screen.findByTestId('nav-item-second')).toBeInTheDocument();
    expect(screen.queryByTestId('nav-item-first')).toBeNull();
  });

  it('the active menu is the one ui.nav.menu names, and a stale value falls back to the first', async () => {
    const menus = [
      row('one', 'app', [{ key: 'first', label: 'First', route: 'core.app.home' }]),
      row('two', 'app', [{ key: 'second', label: 'Second', route: 'core.app.home' }], 1),
    ];
    const named = renderShell('/app/home', { api: API, menus, settings: { 'ui.nav.menu': 'two' } });
    expect(await screen.findByTestId('nav-item-second')).toBeInTheDocument();
    named.unmount();
    renderShell('/app/home', { api: API, menus, settings: { 'ui.nav.menu': 'gone' } });
    expect(await screen.findByTestId('nav-item-first')).toBeInTheDocument();
  });

  it('shows no switcher with one app menu', async () => {
    renderShell('/app/home', { api: API, rows: SEED_ROUTES });
    await screen.findByTestId('user-menu-button');
    expect(screen.queryByTestId('menu-switcher')).toBeNull();
  });
});
