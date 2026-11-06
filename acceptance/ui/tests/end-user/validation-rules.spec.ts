/** P2.26 extraction: client-enforced validation rules in the record form. Not a deployed pass. */
import { api, expect, test, type Collection } from '../../support/ui';
import { RecordFormPage } from '../../support/pages';
import { forSlice } from '../../support/slices';
import type { APIRequestContext } from '@playwright/test';

async function addRule(request: APIRequestContext, collection: Collection, attributes: Record<string, unknown>): Promise<void> {
  const reply = await api(request, 'POST', '/api/validation-rules', { data: { type: 'validation-rules', attributes,
    relationships: { collectionId: { data: { type: 'collections', id: collection.id } } } } });
  expect(reply.status, JSON.stringify(reply.body)).toBe(201);
}

test.describe('P2.26 validation rules in forms', forSlice('p2/26'), () => {
  test('a form reports a client rule before it submits', async ({ page, request, data }) => {
    const collection = await data.defineCollection({ fields: [{ name: 'amount', displayName: 'Amount', type: 'INTEGER' }] }, { recordAccess: { canRead: true, canCreate: true } });
    await addRule(request, collection, { name: 'positive', errorConditionFormula: 'amount < 0', errorMessage: 'Amount cannot be negative', errorField: 'amount', enforceOnClient: true });
    let posts = 0;
    page.on('request', (r) => { if (r.method() === 'POST' && new URL(r.url()).pathname.endsWith(`/api/${collection.name}`)) posts += 1; });
    const form = new RecordFormPage(page);
    await form.gotoNew(collection.name);
    await form.fill('amount', '-1');
    await form.saveButton.click();
    await expect(form.formFields.getByText('Amount cannot be negative')).toBeVisible();
    expect(posts, 'the form sends nothing while a client rule fails').toBe(0);
  });

  test('a rule that is not client-enforced is reported from the server', async ({ page, request, data }) => {
    const collection = await data.defineCollection({ fields: [{ name: 'amount', displayName: 'Amount', type: 'INTEGER' }] }, { recordAccess: { canRead: true, canCreate: true } });
    await addRule(request, collection, { name: 'positive', errorConditionFormula: 'amount < 0', errorMessage: 'Amount cannot be negative', errorField: 'amount' });
    const form = new RecordFormPage(page);
    await form.gotoNew(collection.name);
    await form.fill('amount', '-1');
    const answer = page.waitForResponse((r) => r.request().method() === 'POST' && new URL(r.url()).pathname.endsWith(`/api/${collection.name}`));
    await form.saveButton.click();
    expect((await answer).status()).toBe(422);
    await expect(form.formFields.getByText('Amount cannot be negative')).toBeVisible();
  });
});
