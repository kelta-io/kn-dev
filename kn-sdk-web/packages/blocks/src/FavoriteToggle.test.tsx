/** `kn.favorite-toggle` through the shared core (kn-dev spec p2/22 → Favorites, p2/46 R25). */

import { Toaster } from '@kn/ui';
import { act, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { FavoriteToggle, FavoriteToggleNode } from './FavoriteToggle.tsx';
import { component, renderCoreView } from './testing/coreView.tsx';
import { errorResponse, type FakeRequest, jsonResponse } from './testing/fakeServer.ts';
import { sampleServer } from './testing/harness.tsx';
import { renderBlock } from './testing/render.tsx';
import { createViewRegistry } from './view-runtime/registry.tsx';

const ROW = { type: 'ui-menus', id: '019a3d6e-1111-7c3a-9b1e-4d2f8a6c0302' };

function registry() {
  const base = createViewRegistry();
  const entry = base.get('kn.favorite-toggle');
  if (entry === undefined) throw new Error('kn.favorite-toggle is not compiled');
  return new Map([...base, ['kn.favorite-toggle', { ...entry, Component: FavoriteToggleNode as never }]]);
}

function personal(items: unknown[] | null, writes: { failWith?: number; conflicts?: number } = {}) {
  let conflicts = writes.conflicts ?? 0;
  return (request: FakeRequest): Response | undefined => {
    if (!request.path.startsWith('/api/me/ui-menus')) {
      return undefined;
    }
    if (request.method === 'GET') {
      if (items === null) return jsonResponse(200, { data: [] });
      const row = { ...ROW, attributes: { items } };
      return request.path.endsWith(ROW.id)
        ? jsonResponse(200, { data: row }, { ETag: '"2"' })
        : jsonResponse(200, { data: [row] });
    }
    if (conflicts > 0) {
      conflicts -= 1;
      return errorResponse(409, 'STALE_WRITE', 'The row changed');
    }
    if (writes.failWith !== undefined) {
      return errorResponse(writes.failWith, 'INTERNAL_ERROR', 'Failed');
    }
    return jsonResponse(request.method === 'POST' ? 201 : 200, { data: { ...ROW, attributes: { items: [] } } });
  };
}

function view(props: Record<string, unknown>) {
  return { nodes: [component('fav', 'kn.favorite-toggle', props)] };
}

describe('kn.favorite-toggle', () => {
  it('creates the menu with the first favorite', async () => {
    const user = userEvent.setup();
    const harness = await renderCoreView({
      definition: view({ route: 'core.app.home' }),
      server: { collections: [], fieldTypes: [], intercept: personal(null) },
      registry: registry(),
    });
    const toggle = await screen.findByTestId('favorite-toggle');
    await waitFor(() => expect(toggle).toBeEnabled());
    expect(toggle).toHaveAttribute('aria-pressed', 'false');
    await user.click(toggle);
    await harness.settle();
    const post = harness.server.requests.find((request) => request.method === 'POST');
    expect(post?.body).toMatchObject({
      data: { type: 'ui-menus', attributes: { items: [{ key: 'favorite-1', route: 'core.app.home' }] } },
    });
  });

  it('removes a favorite with If-Match', async () => {
    const user = userEvent.setup();
    const harness = await renderCoreView({
      definition: view({ route: 'core.app.home' }),
      server: { collections: [], fieldTypes: [], intercept: personal([{ key: 'a', route: 'core.app.home' }]) },
      registry: registry(),
    });
    const toggle = await screen.findByTestId('favorite-toggle');
    await waitFor(() => expect(toggle).toHaveAttribute('aria-pressed', 'true'));
    expect(toggle).toHaveAccessibleName('Remove from favorites');
    // Showing the favorites is the list alone; the row (its ETag) is read only to write.
    const menus = () => harness.server.requests.filter((request) => request.path.startsWith('/api/me/ui-menus'));
    expect(menus().map((request) => `${request.method} ${request.path}`)).toEqual(['GET /api/me/ui-menus']);
    await user.click(toggle);
    await harness.settle();
    const patch = harness.server.requests.find((request) => request.method === 'PATCH');
    expect(patch?.headers.get('If-Match')).toBe('"2"');
    expect(menus().map((request) => request.method)).toEqual(['GET', 'GET', 'PATCH', 'GET']);
    expect(patch?.body).toMatchObject({ data: { id: ROW.id, attributes: { items: [] } } });
  });

  it('on a stale write reads the row and applies the change once more', async () => {
    const user = userEvent.setup();
    const harness = await renderCoreView({
      definition: view({ route: 'core.app.home' }),
      server: {
        collections: [],
        fieldTypes: [],
        intercept: personal([{ key: 'a', route: 'core.app.home' }], { conflicts: 1 }),
      },
      registry: registry(),
    });
    const toggle = await screen.findByTestId('favorite-toggle');
    await waitFor(() => expect(toggle).toHaveAttribute('aria-pressed', 'true'));
    await user.click(toggle);
    await harness.settle();
    const patches = harness.server.requests.filter((r) => r.method === 'PATCH');
    expect(patches).toHaveLength(2);
    expect(patches.every((r) => r.headers.get('If-Match') === '"2"')).toBe(true);
    expect(patches[1]?.body).toMatchObject({ data: { attributes: { items: [] } } });
    expect(screen.queryByText('That favorite could not be saved')).toBeNull();
  });

  it('says a failed write once', async () => {
    const user = userEvent.setup();
    const harness = await renderCoreView({
      definition: view({ route: 'core.app.home' }),
      server: { collections: [], fieldTypes: [], intercept: personal([], { failWith: 500 }) },
      registry: registry(),
      wrap: (children) => (
        <>
          {children}
          <Toaster />
        </>
      ),
    });
    const toggle = await screen.findByTestId('favorite-toggle');
    await waitFor(() => expect(toggle).toBeEnabled());
    await act(async () => {
      await user.click(toggle);
    });
    await harness.settle();
    expect(await screen.findByText('That favorite could not be saved')).toBeInTheDocument();
  });

  it('renders nothing without a route', async () => {
    const harness = await renderCoreView({ definition: view({}), registry: registry() });
    expect(screen.queryByTestId('favorite-toggle')).toBeNull();
    expect(harness.server.requests.some((request) => request.path.startsWith('/api/me/ui-menus'))).toBe(false);
  });
});

function standalone(items: unknown[] | null, conflicts = 0) {
  let left = conflicts;
  return (request: FakeRequest): Response | undefined => {
    if (!request.path.includes('/api/me/ui-menus')) {
      return undefined;
    }
    if (request.method === 'GET') {
      if (items === null) return jsonResponse(200, { data: [] });
      const row = { ...ROW, attributes: { items } };
      return request.path.endsWith(ROW.id)
        ? jsonResponse(200, { data: row }, { ETag: '"2"' })
        : jsonResponse(200, { data: [row] });
    }
    if (left > 0) {
      left -= 1;
      return errorResponse(409, 'STALE_WRITE', 'The row changed');
    }
    return jsonResponse(request.method === 'POST' ? 201 : 200, { data: { ...ROW, attributes: { items: [] } } });
  };
}

describe('FavoriteToggle, outside a view', () => {
  it('creates the menu with the first favorite', async () => {
    const user = userEvent.setup();
    const server = sampleServer({ intercept: standalone(null) });
    renderBlock(<FavoriteToggle route="core.app.home" />, { server });
    const toggle = await screen.findByTestId('favorite-toggle');
    await waitFor(() => expect(toggle).toBeEnabled());
    expect(toggle).toHaveAttribute('aria-pressed', 'false');
    await user.click(toggle);
    await waitFor(() => expect(server.requests.some((request) => request.method === 'POST')).toBe(true));
    const post = server.requests.find((request) => request.method === 'POST');
    expect(post?.body).toMatchObject({
      data: { type: 'ui-menus', attributes: { items: [{ key: 'favorite-1', route: 'core.app.home' }] } },
    });
  });

  it('sends If-Match, and on a stale write reads the row and applies the change once more', async () => {
    const user = userEvent.setup();
    const server = sampleServer({ intercept: standalone([{ key: 'a', route: 'core.app.home' }], 1) });
    renderBlock(<FavoriteToggle route="core.app.home" />, { server });
    const toggle = await screen.findByTestId('favorite-toggle');
    await waitFor(() => expect(toggle).toHaveAttribute('aria-pressed', 'true'));
    await user.click(toggle);
    await waitFor(() => expect(server.requests.filter((r) => r.method === 'PATCH')).toHaveLength(2));
    const patches = server.requests.filter((r) => r.method === 'PATCH');
    expect(patches.every((r) => r.headers.get('If-Match') === '"2"')).toBe(true);
    expect(patches[1]?.body).toMatchObject({ data: { attributes: { items: [] } } });
  });

  it('renders nothing with no route and no current page', () => {
    renderBlock(<FavoriteToggle />);
    expect(screen.queryByTestId('favorite-toggle')).toBeNull();
  });
});
