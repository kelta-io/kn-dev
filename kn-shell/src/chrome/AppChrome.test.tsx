import { screen, waitFor } from '@testing-library/react';
import { expect, it } from 'vitest';
import { jsonApi, list, renderShell, SEED_ROUTES } from '../testing/shell.tsx';

it.each([
  { value: 'slate', path: '/app/home', active: true },
  { value: 'default', path: '/app/home', active: false },
  { value: undefined, path: '/app/home', active: false },
  { value: 'unknown', path: '/app/home', active: false },
  { value: 'slate', path: '/portal/home', active: false },
])('uses the effective app appearance ($value, $path)', async ({ value, path, active }) => {
  const rows =
    path === '/portal/home'
      ? SEED_ROUTES.map((row) =>
          row.name === 'core.app.home' ? { ...row, name: 'core.portal.home', path, area: 'portal' as const } : row,
        )
      : SEED_ROUTES;
  renderShell(path, {
    rows,
    settings: value === undefined ? {} : { 'ui.theme.appearance': value },
    api: { 'GET /api/collections': () => list([]) },
  });
  const menu = await screen.findByTestId('user-menu-button');
  expect(Boolean(menu.closest('[data-ui-style="slate"]'))).toBe(active);
});

it.each([
  ['default', 'slate'],
  ['slate', 'default'],
])('refreshes boot appearance %s to the current tenant choice %s', async (previous, current) => {
  renderShell('/app/home', {
    settings: { 'ui.theme.appearance': previous },
    api: {
      'GET /api/collections': () => list([]),
      'GET /api/me/settings/ui.theme.appearance': () =>
        jsonApi(200, {
          data: { type: 'effective-settings', id: 'ui.theme.appearance', attributes: { value: current } },
        }),
    },
  });
  const menu = await screen.findByTestId('user-menu-button');
  await waitFor(() => expect(Boolean(menu.closest('[data-ui-style="slate"]'))).toBe(current === 'slate'));
});
