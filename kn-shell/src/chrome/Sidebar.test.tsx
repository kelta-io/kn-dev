// The frame (kn-dev spec p8/36 R1-R7, R10): the sidebar, the rail and the panel of a narrow window.
import { act, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { UiMenuRow } from '../boot/loads.ts';
import { jsonApi, list, renderShell } from '../testing/shell.tsx';

const count = (n: number) => () =>
  jsonApi(200, { data: { type: 'aggregates', id: 'tasks', attributes: { groups: [{ count: n }] } } });
const API = { 'GET /api/collections': () => list([]), 'GET /api/tasks/_aggregate': count(7) };
const MENUS: readonly UiMenuRow[] = [
  {
    id: 'm',
    name: 'default',
    displayName: 'Work',
    region: 'app',
    sortOrder: 0,
    items: [
      { key: 'home', label: 'Home', icon: 'home', route: 'core.app.home' },
      {
        key: 'tasks',
        label: 'Tasks',
        route: 'core.app.records',
        params: { collection: 'tasks' },
        count: { collection: 'tasks', filters: [{ field: 'done', op: 'eq', value: false }] },
      },
      {
        key: 'more',
        label: 'More',
        icon: 'folder',
        children: [{ key: 'inner', label: 'Inner', route: 'core.app.records', params: { collection: 'notes' } }],
      },
    ],
  },
];

/** A window whose width can change. */
function windowOf(narrow: boolean) {
  let matches = narrow;
  const listeners = new Set<() => void>();
  vi.spyOn(window, 'matchMedia').mockImplementation(
    (query) =>
      ({
        media: query,
        get matches() {
          return query.includes('max-width') && matches;
        },
        addEventListener: (_: string, listener: () => void) => listeners.add(listener),
        removeEventListener: (_: string, listener: () => void) => listeners.delete(listener),
      }) as unknown as MediaQueryList,
  );
  return (next: boolean) =>
    act(() => {
      matches = next;
      for (const listener of [...listeners]) listener();
    });
}

const render = (settings: Readonly<Record<string, unknown>> = {}) =>
  renderShell('/app/home', { api: API, menus: MENUS, settings });

afterEach(() => {
  vi.restoreAllMocks();
});

describe('the sidebar', () => {
  it('holds the brand, search, the menu and the user menu, in that order', async () => {
    render();
    const sidebar = await screen.findByTestId('nav-sidebar');
    const at = (element: Element | null): number => [...sidebar.querySelectorAll('*')].indexOf(element as Element);
    const order = [
      within(sidebar).getByTestId('brand-mark'),
      within(sidebar).getByTestId('command-palette-button'),
      within(sidebar).getByRole('navigation', { name: 'Object navigation' }),
      within(sidebar).getByTestId('user-menu-button'),
    ].map(at);
    expect(order).toEqual([...order].sort((a, b) => a - b));
    expect(screen.getAllByRole('navigation', { name: 'Object navigation' })).toHaveLength(1);
    expect(screen.getAllByRole('main')).toHaveLength(1);
    expect(screen.queryByTestId('nav-menu-button')).toBeNull();
    expect(screen.getByRole('link', { name: 'Skip to navigation' })).toHaveAttribute('href', '#main-navigation');
  });

  it('the rail names every item and says its count', async () => {
    const { user } = render({ 'ui.nav.collapsed': true });
    expect(await screen.findByTestId('app-frame')).toHaveAttribute('data-nav', 'rail');
    expect(screen.getByRole('link', { name: 'Home' })).toHaveAttribute('aria-current', 'page');
    const tasks = await screen.findByRole('link', { name: 'Tasks 7' });
    // No icon: its first letter. The count is a dot; its number is only in the name.
    expect(within(tasks).getByText('T')).toHaveAttribute('aria-hidden', 'true');
    expect(within(screen.getByTestId('nav-count-tasks')).getByText('7')).toHaveClass('sr-only');
    await user.click(screen.getByRole('button', { name: 'More' }));
    expect(await screen.findByRole('link', { name: 'Inner' })).toBeVisible();
    expect(screen.getByRole('button', { name: 'Search pages' })).toBeInTheDocument();
  });

  it('collapsing writes the caller\u2019s own ui.nav.collapsed', async () => {
    const view = render();
    await view.user.click(await screen.findByRole('button', { name: 'Collapse menu' }));
    expect(screen.getByTestId('app-frame')).toHaveAttribute('data-nav', 'rail');
    await waitFor(() => expect(view.ownValues.get('ui.nav.collapsed')?.value).toBe(true));
    await view.user.click(screen.getByRole('button', { name: 'Expand menu' }));
    await waitFor(() => expect(view.ownValues.get('ui.nav.collapsed')?.value).toBe(false));
  });
});

describe('a narrow window', () => {
  it('opens the same menu as a panel, and gives focus back', async () => {
    windowOf(true);
    const { user } = render();
    const button = await screen.findByRole('button', { name: 'Menu' });
    expect(screen.queryByTestId('nav-sidebar')).toBeNull();
    expect(screen.queryByTestId('nav-item-home')).toBeNull();
    await user.click(button);
    const panel = await screen.findByRole('dialog', { name: 'Menu' });
    expect(within(panel).getByRole('navigation', { name: 'Object navigation' })).toBeInTheDocument();
    expect(panel).toContainElement(document.activeElement as HTMLElement);
    // The bar has the brand, search and the user menu; the panel does not repeat them.
    expect(screen.getAllByTestId('user-menu-button')).toHaveLength(1);
    expect(screen.getAllByTestId('command-palette-button')).toHaveLength(1);
    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(button).toHaveFocus();
  });

  it('a choice closes the panel', async () => {
    windowOf(true);
    const { user, router } = render();
    await user.click(await screen.findByRole('button', { name: 'Menu' }));
    await user.click(await screen.findByTestId('nav-item-tasks'));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    await waitFor(() => expect(router.state.location.pathname).toBe('/acme-co/app/o/tasks'));
  });

  it('a width change keeps the page mounted', async () => {
    const resize = windowOf(false);
    render();
    await screen.findByTestId('nav-sidebar');
    const main = screen.getByRole('main');
    resize(true);
    expect(screen.getByTestId('nav-menu-button')).toBeInTheDocument();
    expect(screen.getByRole('main')).toBe(main);
  });
});
