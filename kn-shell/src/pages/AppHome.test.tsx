// Spec p1/11 → Home: the default home draws nothing below the chrome; `kn.favorites` and
// `kn.recent-items` are view blocks a tenant places (here on the home route's page, through the
// page registry, as a home view would).
import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { recordVisit } from '../home/recent.ts';
import { PAGE_REGISTRY } from '../router/registry.ts';
import { MemoryStorage, SLUG } from '../testing/fakes.ts';
import { apiError, jsonApi, list, renderShell } from '../testing/shell.tsx';
import { FavoritesBlock } from '../views/favorites.tsx';
import { RecentItemsBlock } from '../views/recentItems.tsx';
import { SHELL_VIEW_BLOCKS } from '../views/shellBlocks.tsx';

const SCHEMA = { name: 'orders', displayField: 'title', fields: [{ name: 'title', type: 'STRING' }] };
const COLLECTIONS = () =>
  list([
    { type: 'collections', id: 'c1', attributes: { name: 'orders', displayName: 'Orders', active: true } },
    { type: 'collections', id: 'c2', attributes: { name: 'notes', displayName: 'Notes', active: true } },
  ]);
const DEFINITION = () =>
  jsonApi(200, {
    data: {
      type: 'collection-definitions',
      id: 'orders',
      attributes: SCHEMA,
      links: { self: `/${SLUG}/api/collection-definitions/orders` },
    },
  });
const order = (id: string, title: string) => ({
  type: 'orders',
  id,
  attributes: { title },
  links: { self: `/${SLUG}/api/orders/${id}` },
});

/** The home route's page drawn as a home view with both blocks would be. */
const BLOCKS_HOME = {
  ...PAGE_REGISTRY,
  'shell.app-home': () =>
    Promise.resolve(() => (
      <main>
        <FavoritesBlock testId="view-node-favorites" />
        <RecentItemsBlock testId="view-node-recent" />
      </main>
    )),
};

describe('app home', () => {
  it('draws nothing below the chrome: no quick actions, favorites or recent items', async () => {
    const storage = new MemoryStorage();
    recordVisit(storage, SLUG, { collection: 'orders', id: 'kept' });
    const view = renderShell('/app/home', { localStorage: storage, api: { 'GET /api/collections': COLLECTIONS } });
    const home = await screen.findByTestId('app-home-page');
    expect(within(home).getByRole('heading', { level: 1, name: 'Home' })).toHaveClass('sr-only');
    expect(home.textContent).toBe('Home');
    expect(within(home).queryAllByRole('link')).toEqual([]);
    expect(view.requests.some((request) => request.path.startsWith('/api/orders'))).toBe(false);
  });
});

describe('kn.favorites and kn.recent-items', () => {
  it('are shell view blocks', () => {
    const keys = SHELL_VIEW_BLOCKS.map((entry) => entry.key);
    expect(keys).toContain('kn.favorites');
    expect(keys).toContain('kn.recent-items');
  });

  it('kn.favorites lists favorites in stored order, titles read per collection, an unread record hidden', async () => {
    const view = renderShell('/app/home', {
      registry: BLOCKS_HOME,
      api: {
        'GET /api/collections': COLLECTIONS,
        'GET /api/collection-definitions/orders': DEFINITION,
        'GET /api/me/ui-menus': () =>
          list([
            {
              type: 'ui-menus',
              id: 'f',
              attributes: {
                name: 'favorites',
                items: [
                  { key: 'list', route: 'core.app.records', params: { collection: 'orders' } },
                  { key: 'kept', route: 'core.app.record', params: { collection: 'orders', id: 'kept' } },
                  { key: 'hidden', route: 'core.app.record', params: { collection: 'orders', id: 'hidden' } },
                ],
              },
            },
          ]),
        'GET /api/orders': () => list([order('kept', 'Favored order')]),
      },
    });
    const block = await screen.findByTestId('favorites-block');
    expect(await within(block).findByRole('link', { name: /Favored order/ })).toBeVisible();
    expect(
      within(block)
        .getAllByRole('link')
        .map((link) => link.textContent),
    ).toEqual(['Orders', 'Favored order']);
    const reads = view.requests.filter((request) => request.path === '/api/orders');
    expect(reads).toHaveLength(1);
    expect(reads[0]?.query.get('filter[id][in]')).toBe('kept,hidden');
  });

  it('kn.favorites says so when there is none', async () => {
    renderShell('/app/home', { registry: BLOCKS_HOME, api: { 'GET /api/collections': COLLECTIONS } });
    expect(await screen.findByTestId('favorites-empty')).toBeVisible();
  });

  it('kn.recent-items reads titles through the API and drops an entry that answers 404 or 403', async () => {
    const storage = new MemoryStorage();
    recordVisit(storage, SLUG, { collection: 'orders', id: 'forbidden' });
    recordVisit(storage, SLUG, { collection: 'orders', id: 'gone' });
    recordVisit(storage, SLUG, { collection: 'orders', id: 'busy' });
    recordVisit(storage, SLUG, { collection: 'orders', id: 'kept' });
    const { user, router } = renderShell('/app/home', {
      registry: BLOCKS_HOME,
      localStorage: storage,
      api: {
        'GET /api/collections': COLLECTIONS,
        'GET /api/collection-definitions/orders': DEFINITION,
        'GET /api/orders/kept': () => jsonApi(200, { data: order('kept', 'Recently Opened') }),
        'GET /api/orders/gone': () => apiError(404, 'NOT_FOUND'),
        'GET /api/orders/forbidden': () => apiError(403, 'FORBIDDEN'),
        'GET /api/orders/busy': () => apiError(500, 'INTERNAL'),
      },
    });
    const block = await screen.findByTestId('recent-items-block');
    const link = await within(block).findByRole('link', { name: /Recently Opened/ });
    await waitFor(() =>
      expect(JSON.parse(storage.getItem(`kelta:recent-records:${SLUG}`) ?? '[]')).toEqual([
        { collection: 'orders', id: 'kept' },
        { collection: 'orders', id: 'busy' },
      ]),
    );
    await user.click(link);
    await waitFor(() => expect(router.state.location.pathname).toBe(`/${SLUG}/app/o/orders/kept`));
  });

  it('kn.recent-items says so with nothing opened yet', async () => {
    renderShell('/app/home', { registry: BLOCKS_HOME, api: { 'GET /api/collections': COLLECTIONS } });
    expect(await screen.findByTestId('recent-empty')).toBeVisible();
  });
});
