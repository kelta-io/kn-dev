/** P2.26 extraction: an admin manages validation rules in the generated editor. Not a deployed pass. */
import { api, expect, isRecord, test } from '../../support/ui';
import { CollectionDetailPage } from '../../support/pages';
import { forSlice } from '../../support/slices';

test.describe('P2.26 validation rule editor', forSlice('p2/26'), () => {
  test('an admin adds a rule and a record write obeys it', async ({ page, request, data }) => {
    const collection = await data.defineCollection({ fields: [{ name: 'amount', displayName: 'Amount', type: 'INTEGER' }] }, { recordAccess: { canRead: true, canCreate: true } });
    const detail = new CollectionDetailPage(page);
    await detail.goto(collection.id);
    await page.getByRole('tab', { name: /validation rules/i }).click();
    await page.getByRole('button', { name: /new|add/i }).click();
    await page.getByLabel(/^name/i).fill('positive');
    await page.getByLabel(/error condition/i).fill('amount < 0');
    await page.getByLabel(/error message/i).fill('Amount cannot be negative');
    const saved = page.waitForResponse((r) => r.request().method() === 'POST' && new URL(r.url()).pathname.endsWith('/api/validation-rules'));
    await page.getByRole('button', { name: /save|create/i }).click();
    expect((await saved).status()).toBe(201);
    const refused = await api(request, 'POST', `/api/${collection.name}`, { data: { type: collection.name, attributes: { amount: -1 } } });
    expect(refused.status).toBe(422);
    const errors = Array.isArray(refused.body.errors) ? refused.body.errors.filter(isRecord) : [];
    expect(errors[0]?.detail).toBe('Amount cannot be negative');
  });
});
