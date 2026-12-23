/** Draft P8.23 related lists are opted into (specs/p8/23-record-page-work-surface.md, R1-R6). No mocked replies. */
import { forSlice } from '../support/slices';
import { api, attributes, expect, resource, signIn, test } from '../support/runtime';
import { Owned, makeRecord, shellPath, update } from '../support/routing';

const recordUrl = (collection: string, id: string) => shellPath(`/app/o/${collection}/${id}`);

test.describe('P8.23 related lists', forSlice('p8/23'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  let parents: string[];
  test.beforeEach(() => { parents = []; });
  // A related list names the child's field, which keeps the child from being deleted (`409 IN_USE`).
  test.afterEach(async ({ request }) => {
    for (const id of parents) expect((await optIn(request, id, [])).status, 'clear the related lists').toBe(200);
    await owned.drop();
  });

  /** A parent and a child whose `parent` lookup points at it, with `count` child rows under the parent record. */
  async function family(request: Parameters<typeof makeRecord>[0], count: number) {
    const parent = await makeRecord(request, owned);
    parents.push(parent.collectionId);
    const child = await makeRecord(request, owned);
    const link = await api(request, 'POST', '/api/fields', { data: { type: 'fields',
      attributes: { name: 'parent', displayName: 'Parent', fieldType: 'LOOKUP' },
      relationships: { collectionId: { data: { type: 'collections', id: child.collectionId } },
        referenceCollectionId: { data: { type: 'collections', id: parent.collectionId } } } } }, { timeout: 30_000 });
    expect(link.status, JSON.stringify(link.body)).toBe(201);
    for (let i = 1; i <= count; i += 1) {
      const made = await api(request, 'POST', `/api/${child.collection}`, { data: { type: child.collection,
        attributes: { subject: `Child ${i}` }, relationships: { parent: { data: { type: parent.collection, id: parent.record } } } } }, { timeout: 30_000 });
      expect(made.status, JSON.stringify(made.body)).toBe(201);
    }
    return { parent, child };
  }
  const optIn = (request: Parameters<typeof makeRecord>[0], collectionId: string, relatedLists: unknown) =>
    api(request, 'PATCH', `/api/collections/${collectionId}`, { data: { type: 'collections', id: collectionId, attributes: { relatedLists } } }, { timeout: 30_000 });

  // C1, R4, R5: a reverse reference is not a tab until the parent lists it; nothing repeats it as a rail count.
  test('opt in, order, columns: no tab before, one tab with its count after', async ({ page, request }) => {
    const { parent, child } = await family(request, 2);
    await signIn(page);
    await page.goto(recordUrl(parent.collection, parent.record));
    await expect(page.getByTestId('record-detail')).toBeVisible();
    await expect(page.getByRole('tab', { name: /Acceptance records/ })).toHaveCount(0);
    await expect(page.getByTestId('related-more')).toHaveCount(0);

    const saved = await optIn(request, parent.collectionId, [{ collection: child.collection, field: 'parent', label: 'Kids', columns: ['subject'], limit: 5 }]);
    expect(saved.status, JSON.stringify(saved.body)).toBe(200);
    expect(resource(saved.body).id).toBe(parent.collectionId);
    await page.reload();
    const tab = page.getByRole('tab', { name: /Kids/ });
    await expect(tab).toHaveCount(1);
    // The count is the tab's badge, once; the rail has no count card of its own.
    await expect(tab).toContainText('2');
    await tab.click();
    await expect(page.getByTestId(/^related-row-/)).toHaveCount(2);
    await expect(page.getByText('Child 1')).toBeVisible();
  });

  // R3: the served page of a collection lists only what the caller may read.
  test('the served definition lists the opted-in entries only, in order', async ({ request }) => {
    const { parent, child } = await family(request, 0);
    expect((await optIn(request, parent.collectionId, [{ collection: child.collection, field: 'parent' }])).status).toBe(200);
    const served = await api(request, 'GET', `/api/collection-definitions/${parent.collection}`);
    expect(served.status).toBe(200);
    const lists = attributes(served.body).relatedLists as { collection: string; field: string; displayName?: string }[];
    expect(lists.map((entry) => [entry.collection, entry.field])).toEqual([[child.collection, 'parent']]);
    expect((await update(request, parent.collection, parent.record, { subject: 'Still saves' })).status).toBe(200);
    expect((await optIn(request, parent.collectionId, [])).status).toBe(200);
    const none = await api(request, 'GET', `/api/collection-definitions/${parent.collection}`);
    expect(attributes(none.body).relatedLists).toEqual([]);
  });
});
