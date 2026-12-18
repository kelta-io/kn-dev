import { expect, test } from '@playwright/test';
import { call, show, uniqueName } from '../support/api';
import { createCollection, dropCollection } from '../support/fixtures';
import { forSlice } from '../support/slices';
import { authored, exportTree, plan } from '../support/tree';

test('relaxing a seal rule is a destructive plan step', forSlice('p2/47'), async ({ request }) => {
  const collection = await createCollection(request, ['title']);
  try {
    const name = uniqueName('seal');
    const created = await call(request, 'POST', '/api/seal-rules', {
      data: {
        type: 'seal-rules',
        attributes: { name, condition: 'true', errorMessage: 'Sealed' },
        relationships: { collectionId: { data: { type: 'collections', id: collection.id } } },
      },
    });
    expect(created.status, show(created)).toBe(201);
    const files = authored(await exportTree(request));
    const file = files.find((entry) => entry.path.startsWith('seal-rules/') && JSON.parse(entry.content).name === name);
    expect(file).toBeDefined();
    const changed = files.map((entry) => entry === file ? {
      ...entry,
      content: `${JSON.stringify({ ...JSON.parse(entry.content), allowedFields: ['title'] }, null, 2)}\n`,
    } : entry);
    const planned = await plan(request, changed, { mode: 'full' });
    expect(planned.steps).toContainEqual(expect.objectContaining({ type: 'seal-rules', action: 'update', destructive: true }));
    const id = (created.body.data as { id: string }).id;
    const stored = await call(request, 'GET', `/api/seal-rules/${id}`);
    expect(stored.status, show(stored)).toBe(200);
    expect((stored.body.data as { attributes: Record<string, unknown> }).attributes.allowedFields).toEqual([]);
  } finally {
    await dropCollection(request, collection);
  }
});
