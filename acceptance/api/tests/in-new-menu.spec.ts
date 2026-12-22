/**
 * P8.27 R10: `collections.inNewMenu`, the flag that offers a collection in the app's New menu.
 * Off by default, set through the wizard or a PATCH on the collection row, served on
 * `collection-definitions`, and refused on a system collection.
 *
 * Status (2026-12-21): written with the slice, typechecked, not run.
 */
import { expect, test } from '@playwright/test';
import {
  call,
  createUserCollection,
  deleteCollection,
  patch,
  resourceOf,
  show,
  tenantA,
  uniqueName,
} from '../support/collections';
import { forSlice } from '../support/slices';

test.describe('P8.27 New menu flag', forSlice('p8/27'), () => {
  test('a new collection is off the New menu until an admin turns it on (R10)', async ({ request }) => {
    const created = await createUserCollection(request, tenantA, [], { name: uniqueName('acc_p827') });
    try {
      const off = await call(request, tenantA, 'GET', `/api/collection-definitions/${created.name}`);
      expect(off.status, show(off)).toBe(200);
      expect(resourceOf(off).attributes.inNewMenu).toBe(false);
      const on = await patch(request, tenantA, 'collections', created.id, { inNewMenu: true });
      expect(on.status, show(on)).toBe(200);
      const served = await call(request, tenantA, 'GET', `/api/collection-definitions/${created.name}`);
      expect(resourceOf(served).attributes.inNewMenu).toBe(true);
    } finally {
      await deleteCollection(request, tenantA, created);
    }
  });

  test('a system collection cannot be offered in the New menu (R10)', async ({ request }) => {
    const rows = await call(request, tenantA, 'GET', '/api/collections?filter[name][eq]=notifications');
    const id = (rows.body as { data?: Array<{ id: string }> }).data?.[0]?.id;
    test.skip(!id, 'no notifications collection row');
    const refused = await patch(request, tenantA, 'collections', String(id), { inNewMenu: true });
    expect([400, 403], show(refused)).toContain(refused.status);
  });
});
