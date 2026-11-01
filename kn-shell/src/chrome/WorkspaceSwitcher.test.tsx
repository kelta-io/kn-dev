import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { writeSession } from '../auth/storage.ts';
import { ISSUER_BASE, MemoryStorage } from '../testing/fakes.ts';
import { apiError, jsonApi, list, renderShell } from '../testing/shell.tsx';
import { RECENT_TENANTS_KEY } from '../workspaces/recent.ts';

function remembered(): MemoryStorage {
  const storage = new MemoryStorage();
  storage.setItem(
    RECENT_TENANTS_KEY,
    JSON.stringify(
      ['acme-co', 'other-co', 'third-co'].map((slug, i) => ({
        slug,
        name: slug === 'other-co' ? 'Other Workspace' : `Workspace ${slug}`,
        users: [],
        lastUsedAt: 1_000 - i,
      })),
    ),
  );
  writeSession(storage, 'other-co', {
    accessToken: 'a',
    idToken: 'i',
    expiresAt: Date.now() + 60_000,
    issuer: `${ISSUER_BASE}/other-co`,
  });
  return storage;
}

async function openSwitcher(storage: MemoryStorage, tenants = jsonApi(200, { data: [] })) {
  const view = renderShell('/app/home', {
    localStorage: storage,
    api: { 'GET /api/collections': () => list([]), 'GET /api/tenants': () => tenants },
  });
  await view.user.click(await screen.findByTestId('user-menu-button'));
  await view.user.click(await screen.findByTestId('switch-workspace-trigger'));
  await screen.findByTestId('workspace-switcher');
  return view;
}

describe('workspace switcher', () => {
  it('lists the other remembered workspaces, marks a live session, never the current one', async () => {
    await openSwitcher(remembered());
    const other = screen.getByTestId('switch-workspace-other-co');
    expect(other).toHaveTextContent('Other Workspace');
    expect(within(other).getByLabelText('Signed in')).toBeVisible();
    expect(within(screen.getByTestId('switch-workspace-third-co')).queryByLabelText('Signed in')).toBeNull();
    expect(screen.queryByTestId('switch-workspace-acme-co')).toBeNull();
    expect(screen.getByTestId('all-workspaces-menu-item')).toBeVisible();
  });

  it('All workspaces loads the chooser', async () => {
    const view = await openSwitcher(remembered());
    await view.user.click(screen.getByTestId('all-workspaces-menu-item'));
    expect(view.navigation.moves).toEqual([['assign', '/']]);
  });

  it('a workspace that is gone shows not found and stays', async () => {
    const view = await openSwitcher(remembered(), apiError(404, 'TENANT_NOT_FOUND'));
    await view.user.click(screen.getByTestId('switch-workspace-third-co'));
    expect(await screen.findByTestId('workspace-not-found')).toBeVisible();
    expect(view.navigation.moves).toEqual([]);
  });

  it('a found workspace loads its app', async () => {
    const view = await openSwitcher(
      remembered(),
      jsonApi(200, { data: [{ type: 'tenants', id: 't', attributes: { name: 'Other Workspace' } }] }),
    );
    await view.user.click(screen.getByTestId('switch-workspace-other-co'));
    await waitFor(() => expect(view.navigation.moves).toEqual([['assign', '/other-co/app']]));
  });
});
