import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiHandler, list, renderShell, SEED_ROUTES } from '../testing/shell.tsx';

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
  await screen.findByTestId('logout-button');
  return view;
}

describe('user menu', () => {
  it('offers Setup when the caller’s route table has core.setup (spec p2/09a R4)', async () => {
    const view = await openMenu();
    await view.user.click(screen.getByTestId('switch-to-setup'));
    await waitFor(() => expect(view.router.state.location.pathname).toBe('/acme-co/setup'));
  });

  it('offers no Setup when the server left core.setup out, whatever the caller holds', async () => {
    await openMenu(SEED_ROUTES.filter((row) => row.name !== 'core.setup'));
    expect(screen.queryByTestId('switch-to-setup')).toBeNull();
  });

  it('offers API tokens when its route exists and self-service is on (spec p2/01)', async () => {
    const view = await openMenu();
    await view.user.click(screen.getByTestId('api-tokens-menu-item'));
    await waitFor(() => expect(view.router.state.location.pathname).toBe('/acme-co/account/tokens'));
  });

  it('with self-service off, offers API tokens only to a caller who holds one', async () => {
    const off = { 'pat.self-service-enabled': false };
    await openMenu(SEED_ROUTES, off, { 'GET /api/me/tokens': () => list([]) });
    expect(screen.queryByTestId('api-tokens-menu-item')).toBeNull();
  });

  it('with self-service off, a caller who holds a token still reaches the page', async () => {
    const off = { 'pat.self-service-enabled': false };
    const token = { type: 'personal-access-tokens', id: 't1', attributes: { name: 'ci' } };
    const view = renderShell('/app/home', {
      settings: off,
      api: { 'GET /api/collections': () => list([]), 'GET /api/me/tokens': () => list([token]) },
    });
    await view.user.click(await screen.findByTestId('user-menu-button'));
    expect(await screen.findByTestId('api-tokens-menu-item')).toBeVisible();
  });

  it('offers no API tokens without the route', async () => {
    await openMenu(SEED_ROUTES.filter((row) => row.name !== 'core.account.tokens'));
    expect(screen.queryByTestId('api-tokens-menu-item')).toBeNull();
  });
});
