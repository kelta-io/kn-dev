import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { recordVisit } from '../home/recent.ts';
import { MemoryStorage, SLUG } from '../testing/fakes.ts';
import { apiError, jsonApi, list, renderShell } from '../testing/shell.tsx';

const SCHEMA = { name: 'orders', displayField: 'title', fields: [{ name: 'title', type: 'STRING' }] };
const COLLECTIONS = () =>
  list([
    { type: 'collections', id: 'c1', attributes: { name: 'orders', displayName: 'Orders', active: true } },
    { type: 'collections', id: 'c2', attributes: { name: 'notes', displayName: 'Notes', active: true } },
  ]);

describe('app home', () => {
  it('Quick Actions links New <collection> for each collection the user may create in', async () => {
    const { user, router } = renderShell('/app/home', {
      api: { 'GET /api/collections': COLLECTIONS },
      objectPermissions: { notes: { canCreate: false, canRead: true, canEdit: true, canDelete: true } },
    });
    const link = await screen.findByRole('link', { name: 'New Orders' });
    expect(screen.queryByRole('link', { name: 'New Notes' })).toBeNull();
    await user.click(link);
    await waitFor(() => expect(router.state.location.pathname).toBe('/acme-co/app/o/orders/new'));
  });

  it('Recent Items reads titles through the API and drops an entry that answers 404 or 403', async () => {
    const storage = new MemoryStorage();
    recordVisit(storage, SLUG, { collection: 'orders', id: 'forbidden' });
    recordVisit(storage, SLUG, { collection: 'orders', id: 'gone' });
    recordVisit(storage, SLUG, { collection: 'orders', id: 'busy' });
    recordVisit(storage, SLUG, { collection: 'orders', id: 'kept' });
    renderShell('/app/home', {
      localStorage: storage,
      api: {
        'GET /api/collections': COLLECTIONS,
        'GET /api/collection-definitions/orders': () =>
          jsonApi(200, {
            data: {
              type: 'collection-definitions',
              id: 'orders',
              attributes: SCHEMA,
              links: { self: `/${SLUG}/api/collection-definitions/orders` },
            },
          }),
        'GET /api/orders/kept': () =>
          jsonApi(200, {
            data: {
              type: 'orders',
              id: 'kept',
              attributes: { title: 'Recently Opened' },
              links: { self: `/${SLUG}/api/orders/kept` },
            },
          }),
        'GET /api/orders/gone': () => apiError(404, 'NOT_FOUND'),
        'GET /api/orders/forbidden': () => apiError(403, 'FORBIDDEN'),
        'GET /api/orders/busy': () => apiError(500, 'INTERNAL'),
      },
    });
    expect(await screen.findByRole('link', { name: /Recently Opened/ })).toBeVisible();
    await waitFor(() =>
      expect(JSON.parse(storage.getItem(`kelta:recent-records:${SLUG}`) ?? '[]')).toEqual([
        { collection: 'orders', id: 'kept' },
        { collection: 'orders', id: 'busy' },
      ]),
    );
  });

  it('with nothing opened yet, says so', async () => {
    renderShell('/app/home', { api: { 'GET /api/collections': COLLECTIONS } });
    expect(await screen.findByTestId('recent-empty')).toBeVisible();
  });
});
