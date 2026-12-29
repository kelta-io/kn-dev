/** P10.03 R33, R35: a saved view's record form takes a money value in any served currency. */
import { api, createView, definition, dropView, expect, path, required, resource, signIn, test, type Json } from '../support/runtime';
import { forSlice } from '../support/slices';
import { createCollection, dropCollection } from '../support/config';

test('a saved view\'s form enters, changes and inline edits a money value', forSlice('p10/03'), async ({ page, request }) => {
  const owner = await createCollection(request, [
    { name: 'price', type: 'MONEY', money: { currency: { mode: 'variable' } } },
  ], { canRead: true, canCreate: true, canEdit: true, canDelete: true });
  const form = (id?: string) => definition([{
    kind: 'component', id: 'record', type: 'kn.record-form', componentVersion: '1.5.0',
    props: { collection: owner.name, ...(id === undefined ? {} : { id }) }, slots: {}, events: {},
  }]);
  const views: string[] = [];
  const written = (method: string) => page.waitForResponse(response => response.request().method() === method
    && new URL(response.url()).pathname.includes(`/api/${owner.name}`));
  const priceOf = (body: Json) => (resource(body).attributes as Json).price;
  try {
    const create = await createView(request, form());
    views.push(create.id);
    await signIn(page);
    await page.goto(path(create.name));
    const amount = page.getByTestId('field-price');
    const currency = page.getByTestId('field-price-currency');
    await expect(currency.locator('option', { hasText: 'EUR' })).toHaveCount(1);
    // The yen has no minor unit: its amount takes no decimals.
    await currency.selectOption('JPY');
    await amount.pressSequentially('12.5');
    await expect(amount).not.toHaveValue('12.5');
    await currency.selectOption('EUR');
    await amount.fill('12.50');
    const posted = written('POST');
    await page.getByTestId('save-button').click();
    const made = await posted;
    const body = await made.json() as Json;
    expect(made.status(), JSON.stringify(body)).toBe(201);
    expect(priceOf(body)).toEqual({ amount: '12.50', currency: 'EUR' });

    const id = String(resource(body).id);
    const edit = await createView(request, form(id));
    views.push(edit.id);
    await page.goto(path(edit.name));
    await expect(amount).toHaveValue('12.50');
    await expect(currency).toHaveValue('EUR');
    await currency.selectOption('USD');
    const patched = written('PATCH');
    await page.getByTestId('save-button').click();
    expect((await patched).status()).toBe(200);

    // The record page's inline edit reads the same currencies.
    await page.goto(`/${required('UI_TENANT_SLUG')}/app/o/${owner.name}/${id}`);
    const inline = page.getByTestId('inline-field-price');
    await inline.getByRole('button').first().click();
    await expect(currency).toHaveValue('USD');
    await currency.selectOption('EUR');
    const saved = written('PATCH');
    await amount.press('Enter');
    expect((await saved).status()).toBe(200);
    const stored = await api(request, 'GET', `/api/${owner.name}/${id}`);
    expect(priceOf(stored.body)).toEqual({ amount: '12.50', currency: 'EUR' });
  } finally {
    for (const id of views) await dropView(request, id);
    await dropCollection(request, owner, true);
  }
});
