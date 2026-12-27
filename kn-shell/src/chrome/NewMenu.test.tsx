// The app chrome's New button (kn-dev spec p8/27 R11, R12).
import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { list, renderShell } from '../testing/shell.tsx';

const collection = (name: string, displayName: string, inNewMenu: boolean) => ({
  type: 'collections',
  id: name,
  attributes: { name, displayName, active: true, systemCollection: false, inNewMenu },
});

const api = (rows: ReturnType<typeof collection>[]) => ({ 'GET /api/collections': () => list(rows) });

describe('new menu', () => {
  it('lists opted-in collections the caller may create, by display name; a choice opens the new-record page', async () => {
    const view = renderShell('/app/home', {
      objectPermissions: {
        locked: { canCreate: false, canRead: true, canEdit: true, canDelete: true },
      },
      api: api([
        collection('zebras', 'Zebras', true),
        collection('apples', 'Apples', true),
        collection('locked', 'Locked', true),
        collection('hidden', 'Hidden', false),
      ]),
    });
    const trigger = await screen.findByTestId('new-menu-button');
    expect(trigger).toHaveAccessibleName('New');
    await view.user.click(trigger);
    const items = await screen.findAllByRole('menuitem');
    expect(items.map((item) => item.textContent)).toEqual(['Apples', 'Zebras']);
    expect(screen.queryByTestId('new-menu-locked')).toBeNull();
    expect(screen.queryByTestId('new-menu-hidden')).toBeNull();
    await view.user.click(screen.getByTestId('new-menu-zebras'));
    await waitFor(() => expect(view.router.state.location.pathname).toBe('/acme-co/app/o/zebras/new'));
  });

  it('draws no button when no collection qualifies', async () => {
    renderShell('/app/home', { api: api([collection('hidden', 'Hidden', false)]) });
    await screen.findByTestId('user-menu-button');
    expect(screen.queryByTestId('new-menu-button')).toBeNull();
  });

  it('makes no request beyond the collection list', async () => {
    const view = renderShell('/app/home', { api: api([collection('apples', 'Apples', true)]) });
    await screen.findByTestId('new-menu-button');
    const paths = new Set(view.requests.map((request) => request.path));
    expect([...paths].filter((path) => path.includes('apples'))).toEqual([]);
  });
});
