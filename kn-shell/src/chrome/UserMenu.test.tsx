import { screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { list, renderShell, SEED_ROUTES } from '../testing/shell.tsx';

async function openMenu(rows = SEED_ROUTES) {
  const view = renderShell('/app/home', { rows, api: { 'GET /api/collections': () => list([]) } });
  await view.user.click(await screen.findByTestId('user-menu-button'));
  await screen.findByTestId('logout-button');
  return view;
}

describe('user menu', () => {
  it('offers Setup when the caller’s route table has core.setup (spec p2/09a R4)', async () => {
    const view = await openMenu();
    await view.user.click(screen.getByTestId('switch-to-setup'));
    expect(view.router.state.location.pathname).toBe('/acme-co/setup');
  });

  it('offers no Setup when the server left core.setup out, whatever the caller holds', async () => {
    await openMenu(SEED_ROUTES.filter((row) => row.name !== 'core.setup'));
    expect(screen.queryByTestId('switch-to-setup')).toBeNull();
  });
});
