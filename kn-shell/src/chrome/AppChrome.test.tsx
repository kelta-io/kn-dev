import { screen } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { list, renderShell, SEED_ROUTES } from '../testing/shell.tsx';

afterEach(() => vi.unstubAllEnvs());

it.each([
  { tenant: 'acme-co', dev: true, path: '/app/home', active: true },
  { tenant: '', dev: true, path: '/app/home', active: false },
  { tenant: 'another-workspace', dev: true, path: '/app/home', active: false },
  { tenant: 'acme-co', dev: false, path: '/app/home', active: false },
  { tenant: 'acme-co', dev: true, path: '/portal/home', active: false },
])(
  'scopes Slate to the opted-in development workspace ($tenant, $dev, $path)',
  async ({ tenant, dev, path, active }) => {
    vi.stubEnv('VITE_KN_SLATE_TENANT', tenant);
    vi.stubEnv('DEV', dev);
    const rows =
      path === '/portal/home'
        ? SEED_ROUTES.map((row) =>
            row.name === 'core.app.home' ? { ...row, name: 'core.portal.home', path, area: 'portal' as const } : row,
          )
        : SEED_ROUTES;
    renderShell(path, { rows, api: { 'GET /api/collections': () => list([]) } });
    const menu = await screen.findByTestId('user-menu-button');
    expect(Boolean(menu.closest('[data-ui-style="slate"]'))).toBe(active);
  },
);
