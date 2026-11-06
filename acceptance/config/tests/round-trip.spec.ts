/** Draft P2/31 round trip, for every config type the stack serves (README → Definition of done). */
import { expect, test } from '@playwright/test';
import { emptyTenant, show } from '../support/api';
import { createCollection, dropCollection } from '../support/fixtures';
import { applyTree, authored, exportTree, plan } from '../support/tree';
import { forSlice } from '../support/slices';

test.describe('round trip', forSlice('p2/31'), () => {
  test('export, apply to an empty tenant, export again is byte-identical', async ({ request }) => {
    test.skip(emptyTenant === null, 'EMPTY_TOKEN is not set');
    if (emptyTenant === null) return;
    const built = await createCollection(request, ['title']);
    try {
      const source = await exportTree(request);
      // Grants in the tree are access steps, so the first apply needs consent (p2/31 R18).
      const result = await applyTree(request, source, { client: emptyTenant, allowDestructive: true });
      expect(result.status, show(result)).toBe(201);
      expect(await exportTree(request, emptyTenant)).toEqual(source);
      expect((await plan(request, source, {}, emptyTenant)).empty).toBe(true);
      expect((await plan(request, authored(source), { mode: 'full' }, emptyTenant)).empty).toBe(true);
    } finally {
      await dropCollection(request, built);
    }
  });
});
