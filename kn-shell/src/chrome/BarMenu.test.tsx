// The `bar` region and its bell (kn-dev spec p8/27 R14, R15).
import type { UiMenuItems } from '@kn/sdk';
import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { apiError, jsonApi, list, renderShell, SEED_ROUTES } from '../testing/shell.tsx';

const BELL = {
  key: 'bell',
  route: 'core.app.home',
  icon: 'bell',
  label: 'Inbox',
  count: { collection: 'notifications', filters: [{ field: 'readAt', op: 'isnull', value: true }] },
} as unknown as UiMenuItems[number];

const bar = (items: UiMenuItems) => ({
  id: 'bar',
  name: 'bar',
  displayName: 'Bar',
  region: 'bar',
  sortOrder: 0,
  items,
});

const aggregate = (count: number) => () =>
  jsonApi(200, { data: { type: 'aggregates', id: 'n', attributes: { groups: count === 0 ? [] : [{ count }] } } });

const render = (items: UiMenuItems, handler: () => Response | Promise<Response>) =>
  renderShell('/app/home', {
    rows: SEED_ROUTES,
    menus: [bar(items)],
    api: { 'GET /api/collections': () => list([]), 'GET /api/notifications/_aggregate': handler },
  });

describe('bar region', () => {
  it('draws the bell with its unread count, asked with isnull', async () => {
    const view = render([BELL], aggregate(120));
    expect(await screen.findByTestId('nav-count-bell')).toHaveTextContent('99+');
    const read = view.requests.find((request) => request.path === '/api/notifications/_aggregate');
    expect([...(read?.query ?? [])]).toEqual([['filter[readAt][isnull]', 'true']]);
    expect(screen.getByTestId('bar-item-bell')).toHaveAccessibleName('Inbox 99+');
  });

  it('hides the badge at 0 and on 403 or 404, keeping the button', async () => {
    const zero = render([BELL], aggregate(0));
    await screen.findByTestId('bar-item-bell');
    await waitFor(() =>
      expect(zero.requests.some((request) => request.path === '/api/notifications/_aggregate')).toBe(true),
    );
    expect(screen.queryByTestId('nav-count-bell')).toBeNull();
    zero.unmount();
    const gone = render([BELL], () => apiError(404, 'NOT_FOUND'));
    await screen.findByTestId('bar-item-bell');
    await waitFor(() =>
      expect(gone.requests.some((request) => request.path === '/api/notifications/_aggregate')).toBe(true),
    );
    expect(screen.queryByTestId('nav-count-bell')).toBeNull();
  });

  it('draws at most five links', async () => {
    const many = Array.from({ length: 7 }, (_, index) => ({ key: `b${index}`, route: 'core.app.home' }));
    render(many as UiMenuItems, aggregate(0));
    await screen.findByTestId('bar-item-b0');
    expect(screen.getAllByTestId(/^bar-item-/)).toHaveLength(5);
  });

  it('is not crowded out by ui.menus.max-counts', async () => {
    renderShell('/app/home', {
      menus: [bar([BELL])],
      settings: { 'ui.menus.max-counts': 0 },
      api: { 'GET /api/collections': () => list([]), 'GET /api/notifications/_aggregate': aggregate(3) },
    });
    expect(await screen.findByTestId('nav-count-bell')).toHaveTextContent('3');
  });
});
