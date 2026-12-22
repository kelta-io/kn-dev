// Spec p8/27 R1, R4, R8: Home is the seeded view `core.home` (drawn by the core, tested in
// kn-ui-core and the acceptance suites). `shell.app-home` stays registered for a tenant's route
// override: it draws nothing below the chrome. The recents' browser key is gone (R8).
import { screen, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { list, renderShell } from '../testing/shell.tsx';

describe('app home page component', () => {
  it('draws nothing below the chrome when a route still targets it', async () => {
    renderShell('/app/home', { api: { 'GET /api/collections': () => list([]) } });
    const home = await screen.findByTestId('app-home-page');
    expect(within(home).getByRole('heading', { level: 1, name: 'Home' })).toHaveClass('sr-only');
    expect(home.textContent).toBe('Home');
    expect(within(home).queryAllByRole('link')).toEqual([]);
  });

  it('no longer keeps recents in the browser', async () => {
    const view = renderShell('/app/home', { api: { 'GET /api/collections': () => list([]) } });
    await screen.findByTestId('app-home-page');
    expect(view.requests.some((request) => request.path.startsWith('/api/orders'))).toBe(false);
  });
});
