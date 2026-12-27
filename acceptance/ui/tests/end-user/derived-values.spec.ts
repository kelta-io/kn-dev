/** P8.16 derived values in the record form (specs/p8/16-reactive-record-forms.md R19, R20). */
import { api, expect, test } from '../../support/ui';
import { RecordFormPage } from '../../support/pages';
import { forSlice } from '../../support/slices';
import { dropView, formView, viewPath } from '../../support/tree';

const ACCESS = { recordAccess: { canRead: true, canCreate: true, canEdit: true } };

test.describe('P8.16 derived values in forms', forSlice('p8/16'), () => {
  test('picking a price fills the list price and the net total', async ({ page, data }) => {
    const prices = await data.defineCollection({ displayField: 'name', fields: [
      { name: 'name', displayName: 'Name', type: 'STRING', required: true },
      { name: 'amount', displayName: 'Amount', type: 'DOUBLE' },
    ] }, ACCESS);
    const lines = await data.defineCollection({ displayField: 'name', fields: [
      { name: 'name', displayName: 'Name', type: 'STRING', required: true },
      { name: 'price', displayName: 'Price', type: 'LOOKUP', referenceTarget: prices.name },
      { name: 'quantity', displayName: 'Quantity', type: 'INTEGER' },
      { name: 'listPrice', displayName: 'List price', type: 'DOUBLE',
        derive: { expression: 'amount', lookups: { amount: { reference: 'price', field: 'amount' } }, editable: true } },
      { name: 'netTotal', displayName: 'Net total', type: 'DOUBLE', derive: { expression: 'listPrice * quantity' } },
    ] }, ACCESS);
    await data.createRecord(prices, { name: 'Standard', amount: 12.5 });

    const form = new RecordFormPage(page);
    await form.gotoNew(lines.name);
    await form.fill('name', 'First line');
    await form.fill('quantity', '2');
    // R19: the lookup is read when its reference changes; the chain follows in the client.
    await page.getByTestId('field-price').click();
    await page.getByTestId('field-price').fill('Stand');
    await page.getByRole('option', { name: /Standard/ }).click();
    await expect(page.getByTestId('field-listPrice')).toHaveValue('12.5');
    const net = page.getByTestId('field-netTotal');
    await expect(net).toHaveValue('25');
    // R20: a non-editable derived field is read-only and left to the server.
    await expect(net).not.toBeEditable();
    await form.fill('quantity', '3');
    await expect(net).toHaveValue('37.5');

    const sent = page.waitForRequest((r) => r.method() === 'POST' && new URL(r.url()).pathname.endsWith(`/api/${lines.name}`));
    const answered = page.waitForResponse((r) => r.request().method() === 'POST' && new URL(r.url()).pathname.endsWith(`/api/${lines.name}`));
    await form.saveButton.click();
    const attributes = ((await sent).postDataJSON() as { data: { attributes: Record<string, unknown> } }).data.attributes;
    expect(attributes).not.toHaveProperty('netTotal');
    expect(attributes).not.toHaveProperty('listPrice');
    const response = await answered;
    expect(response.status()).toBe(201);
    const id = String(((await response.json()) as { data: { id: string } }).data.id);
    const stored = await api(page.request, 'GET', `/api/${lines.name}/${id}`);
    expect((stored.body.data as { attributes: Record<string, unknown> }).attributes).toMatchObject({ listPrice: 12.5, netTotal: 37.5 });

    // R19: an edit previews too, and leaves the derived fields to the server.
    await form.gotoEdit(lines.name, id);
    await expect(net).toHaveValue('37.5');
    await form.fill('quantity', '4');
    await expect(net).toHaveValue('50');
    const patched = page.waitForResponse((r) => r.request().method() === 'PATCH' && new URL(r.url()).pathname.endsWith(`/api/${lines.name}/${id}`));
    await form.saveButton.click();
    const patch = await patched;
    expect(patch.status()).toBe(200);
    expect((patch.request().postDataJSON() as { data: { attributes: Record<string, unknown> } }).data.attributes).toEqual({ quantity: 4 });
    const edited = await api(page.request, 'GET', `/api/${lines.name}/${id}`);
    expect((edited.body.data as { attributes: Record<string, unknown> }).attributes).toMatchObject({ listPrice: 12.5, netTotal: 50 });
  });
});

test.describe('P8.36 the form summary', forSlice('p8/36'), () => {
  test('the summary follows the form', async ({ page, data }) => {
    const deals = await data.defineCollection({ displayField: 'name', fields: [
      { name: 'name', displayName: 'Name', type: 'STRING', required: true },
      { name: 'price', displayName: 'Price', type: 'DOUBLE' },
      { name: 'quantity', displayName: 'Quantity', type: 'INTEGER' },
      { name: 'net', displayName: 'Net total', type: 'DOUBLE', derive: { expression: 'price * quantity' } },
    ] }, ACCESS);
    const view = await formView(page.request, deals.name, { summaryFields: ['name', 'net'] });
    try {
      await page.setViewportSize({ width: 1440, height: 900 });
      await page.goto(viewPath(view));
      const card = page.getByTestId('form-summary-card');
      await expect(card.getByRole('heading', { name: 'Summary' })).toBeVisible();
      await page.getByTestId('field-name').fill('Deal one');
      await expect(card.getByTestId('form-summary-name')).toContainText('Deal one');
      await page.getByTestId('field-price').fill('12.5');
      await page.getByTestId('field-quantity').fill('3');
      await expect(card.getByTestId('form-summary-net')).toContainText('37.5');
      // R42: beside the fields when the form is wide, under them when it is not.
      const fields = page.getByTestId('form-fields');
      const place = async () => ({ card: await card.boundingBox(), fields: await fields.boundingBox() });
      const wide = await place();
      expect(wide.card?.x ?? 0).toBeGreaterThanOrEqual((wide.fields?.x ?? 0) + (wide.fields?.width ?? 0));
      await page.setViewportSize({ width: 700, height: 900 });
      await expect.poll(async () => {
        const narrow = await place();
        return (narrow.card?.y ?? 0) >= (narrow.fields?.y ?? 0) + (narrow.fields?.height ?? 0);
      }).toBe(true);
    } finally { await dropView(page.request, view); }
  });
});
