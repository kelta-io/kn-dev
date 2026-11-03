/** Approved P2/16 actual Next UI jobs. Real API, shared editor and production WASM;
 * no mocks, SQL, test-only endpoints or feature/fixture skips. Not a deployed result.
 */
import type { APIRequestContext, Locator, Page } from '@playwright/test';
import { api, expect, isRecord, test, uniqueName, waitForContentReady, type Collection } from '../../support/ui';
import { CollectionDetailPage, CollectionWizardPage, RecordDetailPage, RecordFormPage, RecordListPage } from '../../support/pages';
import { forSlice } from '../../support/slices';

function attributes(body: Record<string, unknown>): Record<string, unknown> {
  return isRecord(body.data) && isRecord(body.data.attributes) ? body.data.attributes : {};
}
function rows(body: Record<string, unknown>): Record<string, unknown>[] {
  return Array.isArray(body.data) ? body.data.filter(isRecord) : [];
}

/**14 deliberately has no implicit custom-collection access. Grant only this new collection. */
async function grantCurrentProfile(request: APIRequestContext, collection: Collection): Promise<void> {
  const me = await api(request, 'GET', '/api/me');
  expect(me.status, 'current authenticated principal').toBe(200);
  const data = isRecord(me.body.data) ? me.body.data : {};
  const relationships = isRecord(data.relationships) ? data.relationships : {};
  const profile = isRecord(relationships.profile) && isRecord(relationships.profile.data) ? relationships.profile.data : {};
  expect(typeof profile.id, 'real current profile relationship').toBe('string');
  const grant = await api(request, 'POST', '/api/profile-object-permissions', { data: {
    type: 'profile-object-permissions', attributes: { canRead: true, canCreate: true, canEdit: true, canDelete: true },
    relationships: {
      profileId: { data: { type: 'profiles', id: profile.id } },
      collectionId: { data: { type: 'collections', id: collection.id } },
    },
  } });
  expect(grant.status, 'ordinary current-profile object grant for owned collection').toBe(201);
  await expect.poll(async () => (await api(request, 'GET', `/api/${collection.name}?page[size]=1`)).status).toBe(200);
}

async function fields(request: APIRequestContext, collection: Collection): Promise<Record<string, unknown>[]> {
  const result = await api(request, 'GET', `/api/fields?filter[collectionId][eq]=${collection.id}&page[size]=100`);
  expect(result.status).toBe(200);
  return rows(result.body);
}
async function editor(page: Page): Promise<Locator> {
  const dialog = page.getByTestId('field-dialog');
  await expect(dialog).toBeVisible();
  return dialog;
}
async function startFormula(page: Page, name: string, expression: string): Promise<Locator> {
  const dialog = await editor(page);
  await dialog.getByTestId('field-dialog-name').fill(name);
  await dialog.getByTestId('field-dialog-display-name').fill(name === 'total' ? 'Total' : name);
  await dialog.getByTestId('field-dialog-type').selectOption('FORMULA');
  await dialog.getByTestId('formula-expression').fill(expression);
  await dialog.getByTestId('formula-return-type').selectOption('NUMBER');
  return dialog;
}
async function check(page: Page, dialog: Locator): Promise<Record<string, unknown>> {
  const response = page.waitForResponse(r => r.request().method() === 'POST' && new URL(r.url()).pathname.endsWith('/api/formula-checks'));
  await dialog.getByRole('button', { name: /^check formula$/i }).click();
  const result = await response;
  expect(result.status(), 'generated formula-checks command returns201').toBe(201);
  expect(result.headers()['content-type']?.startsWith('application/vnd.api+json')).toBe(true);
  const body: unknown = await result.json();
  expect(isRecord(body) && isRecord(body.data) && body.data.type === 'formula-checks').toBe(true);
  return isRecord(body) ? attributes(body) : {};
}
function detailValue(page: Page, label: string): Locator {
  return page.getByTestId('field-values').locator('dt').filter({ hasText: new RegExp(`^${label}$`) }).locator('xpath=following-sibling::dd[1]');
}

test.describe('P2.16 formula fields', forSlice('p2/16'), () => {
  test('wizard saves formula and forward source in one prospective definition without hidden creates', async ({ page, request, data }) => {
    const name = uniqueName('formula_wizard');
    const wizard = new CollectionWizardPage(page);
    const writes: string[] = [];
    const checks: string[] = [];
    page.on('request', r => {
      const path = new URL(r.url()).pathname;
      if (r.method() === 'POST' && /\/api\/(collection-definitions|collections|fields)$/.test(path)) writes.push(path);
      if (r.method() === 'POST' && path.endsWith('/api/formula-checks')) checks.push(path);
    });
    await wizard.goto();
    await wizard.fillBasics({ displayName: `Formula ${name}`, name });
    await wizard.nextButton.click();
    await wizard.addFieldButton.click();
    // The forward source does not exist, even in the local draft, until after this formula.
    const dialog = await startFormula(page, 'total', 'quantity * 2');
    await expect(dialog.getByRole('button', { name: /^check formula$/i })).toBeDisabled();
    await expect(dialog.getByRole('button', { name: /^preview$/i })).toBeDisabled();
    await expect(dialog.getByTestId('formula-samples')).toHaveCount(0);
    await dialog.getByRole('button', { name: /^add field$/i }).click();
    await expect(dialog).toHaveCount(0);
    await wizard.addField({ name: 'quantity', displayName: 'Quantity', type: 'DOUBLE' });
    expect(writes, 'editing a prospective schema creates no hidden collection or fields').toEqual([]);
    expect(checks, 'no invented persisted collection id for Check').toEqual([]);
    const before = await api(request, 'GET', `/api/collections?filter[name][eq]=${encodeURIComponent(name)}`);
    expect(before.status).toBe(200);
    expect(rows(before.body).length).toBe(0);
    await wizard.nextToReview();
    const saved = page.waitForResponse(r => r.request().method() === 'POST' && new URL(r.url()).pathname.endsWith('/api/collection-definitions'));
    await wizard.createButton.click();
    const result = await saved;
    expect(result.status(), 'one atomic prospective collection definition').toBe(201);
    await data.track(name);
    await expect(new CollectionDetailPage(page).container).toBeVisible();
    expect(writes.length).toBe(1);
    expect(writes[0]?.endsWith('/api/collection-definitions')).toBe(true);
    const posted: unknown = result.request().postDataJSON();
    const attrs = isRecord(posted) ? attributes(posted) : {};
    const drafts = Array.isArray(attrs.fields) ? attrs.fields.filter(isRecord) : [];
    expect(drafts.find(f => f.name === 'total')?.formula).toEqual({ expression: 'quantity * 2', returnType: 'NUMBER' });
    expect(drafts.some(f => f.name === 'quantity')).toBe(true);
    const found = await api(request, 'GET', `/api/collections?filter[name][eq]=${encodeURIComponent(name)}`);
    const row = rows(found.body)[0];
    if (!row) throw new Error('saved collection not found');
    const stored = await fields(request, { id: String(row.id), name, displayName: `Formula ${name}` });
    const total = stored.find(f => isRecord(f.attributes) && f.attributes.name === 'total');
    expect(isRecord(total?.attributes) ? total.attributes.formula : null).toEqual({ expression: 'quantity * 2', returnType: 'NUMBER' });
  });

  test('existing field editor preserves invalid drafts and checks exact decimal samples with real WASM preview', async ({ page, request, data }) => {
    const collection = await data.defineCollection({ fields: [{ name: 'quantity', displayName: 'Quantity', type: 'DOUBLE' }] }, { deferRecordRouteUntilAuthorized: true });
    await grantCurrentProfile(request, collection);
    const detail = new CollectionDetailPage(page);
    await detail.goto(collection.id);
    await detail.addFieldButton.click();
    const dialog = await startFormula(page, 'total', 'quantity +');
    const bad = await check(page, dialog);
    expect(bad.valid).toBe(false);
    expect(Array.isArray(bad.diagnostics) && bad.diagnostics.length > 0).toBe(true);
    await expect(dialog.getByTestId('formula-expression')).toHaveValue('quantity +');
    await dialog.getByTestId('formula-check-result').getByRole('button').first().click();
    await expect(dialog.getByTestId('formula-expression')).toBeFocused();
    await expect(dialog.getByTestId('formula-expression')).toHaveValue('quantity +');
    await expect(dialog.getByRole('button', { name: /^preview$/i })).toBeDisabled();
    const invalidSave = page.waitForResponse(r => r.request().method() === 'POST' && new URL(r.url()).pathname.endsWith('/api/fields'));
    await dialog.getByRole('button', { name: /^add field$/i }).click();
    expect((await invalidSave).status(), 'invalid expression is rejected by actual metadata pipeline').toBe(400);
    await expect(dialog).toBeVisible();
    await expect(dialog.getByTestId('formula-expression')).toHaveValue('quantity +');
    await dialog.getByTestId('formula-expression').fill('quantity + 0.2');
    const samples = dialog.getByTestId('formula-samples');
    await samples.fill('{"quantity":9007199254740993.125}');
    await expect(samples).toHaveAttribute('aria-invalid', 'true');
    await expect(dialog.getByRole('button', { name: /^check formula$/i })).toBeDisabled();
    await samples.fill('{"quantity":"9007199254740993.125"}');
    const wasm: string[] = [];
    page.on('response', r => { if (new URL(r.url()).pathname.endsWith('.wasm') && r.status() === 200) wasm.push(r.url()); });
    const good = await check(page, dialog);
    expect(good.valid).toBe(true);
    expect(isRecord(good.preview) ? good.preview.value : null).toBe('9007199254740993.325');
    expect(wasm.length, 'Check does not import/fetch preview WASM').toBe(0);
    const loadedWasm = page.waitForResponse(r => new URL(r.url()).pathname.endsWith('.wasm') && r.status() === 200);
    await dialog.getByRole('button', { name: /^preview$/i }).click();
    await loadedWasm;
    await expect(dialog.getByTestId('formula-preview').locator('output')).toHaveText('9007199254740993.325');
    expect(wasm.length, 'actual candidate WASM was loaded for scalar preview').toBeGreaterThan(0);
    const save = page.waitForResponse(r => r.request().method() === 'POST' && new URL(r.url()).pathname.endsWith('/api/fields'));
    await dialog.getByRole('button', { name: /^add field$/i }).click();
    expect((await save).status()).toBe(201);
    await expect(dialog).toHaveCount(0);
    await page.reload();
    await waitForContentReady(page, detail.title);
    const names = await detail.fieldNames();
    await page.getByTestId(`edit-field-button-${names.indexOf('total')}`).click();
    const editing = await editor(page);
    await expect(editing.getByTestId('formula-return-type')).toBeDisabled();
    await expect(editing.getByTestId('formula-expression')).toHaveValue('quantity + 0.2');
    await editing.getByTestId('formula-expression').fill('quantity + 0.3');
    const update = page.waitForResponse(r => r.request().method() === 'PATCH' && /\/api\/fields\/[^/]+$/.test(new URL(r.url()).pathname));
    await editing.getByRole('button', { name: /^save$/i }).click();
    expect((await update).status()).toBe(200);
    await expect(editing).toHaveCount(0);
    await page.reload();
    const stored = await fields(request, collection);
    const total = stored.find(f => isRecord(f.attributes) && f.attributes.name === 'total');
    expect(isRecord(total?.attributes) ? total.attributes.formula : null).toEqual({ expression: 'quantity + 0.3', returnType: 'NUMBER' });
  });

  test('record list and detail display exact computed decimals and typed-null diagnostics without edit or query controls', async ({ page, request, data }) => {
    const collection = await data.defineCollection({ displayField: 'name', fields: [
      { name: 'name', displayName: 'Name', type: 'STRING' },
      { name: 'amount', displayName: 'Amount', type: 'CURRENCY' },
      { name: 'denominator', displayName: 'Denominator', type: 'INTEGER' },
      { name: 'total', displayName: 'Total', type: 'FORMULA', formula: { expression: 'amount * 3', returnType: 'NUMBER' } },
      { name: 'ratio', displayName: 'Ratio', type: 'FORMULA', formula: { expression: '1 / denominator', returnType: 'NUMBER' } },
    ] }, { deferRecordRouteUntilAuthorized: true });
    await grantCurrentProfile(request, collection);
    const id = await data.createRecord(collection, { name: 'Formula acceptance', amount: '1234567890123456.12', amount_currency_code: 'USD', denominator: 0 });
    const read = await api(request, 'GET', `/api/${collection.name}/${id}`);
    expect(read.status).toBe(200);
    // Approved05 >15-significant-digit CURRENCY transport is decimal text. The fixture
    // sends a quoted string through api()'s JSON.stringify, never a JS numeric literal.
    expect(typeof attributes(read.body).amount, 'authoritative source remains decimal text').toBe('string');
    expect(attributes(read.body).amount).toBe('1234567890123456.12');
    expect(/"amount"\s*:\s*"1234567890123456\.12"/.test(read.text), 'raw HTTP source token retains every digit').toBe(true);
    expect(attributes(read.body).total).toBe('3703703670370368.36');
    expect(attributes(read.body).ratio).toBeNull();
    const resource = isRecord(read.body.data) ? read.body.data : {};
    const meta = isRecord(resource.meta) && isRecord(resource.meta.formulaErrors) ? resource.meta.formulaErrors : {};
    expect(isRecord(meta.ratio) ? meta.ratio.code : null).toBe('DIVISION_BY_ZERO');
    const list = RecordListPage.app(page, collection.name);
    await list.goto();
    expect(await list.column('Total')).toEqual(['3703703670370368.36']);
    expect((await list.column('Ratio'))[0]).toContain('DIVISION_BY_ZERO');
    await expect(page.getByTestId('header-total').getByRole('button')).toHaveCount(0);
    await expect(page.getByTestId('header-ratio').getByRole('button')).toHaveCount(0);
    await expect(page.getByTestId('header-name').getByRole('button')).toBeVisible();
    await expect(page.getByTestId('filter-total')).toHaveCount(0);
    await expect(page.getByTestId('filter-ratio')).toHaveCount(0);
    const detail = new RecordDetailPage(page);
    await detail.goto(collection.name, id);
    await expect(detailValue(page, 'Total')).toHaveText('3703703670370368.36');
    await expect(detailValue(page, 'Ratio')).toContainText('null');
    await expect(detailValue(page, 'Ratio').getByRole('status')).toContainText('DIVISION_BY_ZERO');
    await expect(page.getByTestId('inline-field-total')).toHaveCount(0);
    await expect(page.getByTestId('inline-field-ratio')).toHaveCount(0);
    const form = new RecordFormPage(page);
    await form.gotoEdit(collection.name, id);
    await expect(page.getByTestId('field-total')).toHaveCount(0);
    await expect(page.getByTestId('field-ratio')).toHaveCount(0);
    await expect(page.getByTestId('field-name')).toBeVisible();
    await expect(page.getByTestId('field-amount')).toHaveValue('1234567890123456.12');
    const currency = page.getByTestId('field-amount-currency_code');
    await expect(currency).toHaveValue('USD');
    const changed = page.waitForResponse(r => r.request().method() === 'PATCH' && new URL(r.url()).pathname.endsWith(`/api/${collection.name}/${id}`));
    // Actual common compound control: edit only its catalog companion, not amount.
    await currency.fill('EUR');
    await form.saveButton.click();
    expect((await changed).status(), 'companion-only real UI PATCH succeeds').toBe(200);
    const preserved = await api(request, 'GET', `/api/${collection.name}/${id}`);
    expect(preserved.status).toBe(200);
    expect(attributes(preserved.body).amount, 'common form never resends rounded source pennies').toBe('1234567890123456.12');
    expect(/"amount"\s*:\s*"1234567890123456\.12"/.test(preserved.text), 'actual source wire remains exact after companion-only edit').toBe(true);
    expect(attributes(preserved.body).amount_currency_code).toBe('EUR');
    expect(attributes(preserved.body).total).toBe('3703703670370368.36');
    await detail.goto(collection.name, id);
    await expect(detailValue(page, 'Total')).toHaveText('3703703670370368.36');
    expect((await detailValue(page, 'Amount').innerText()).replace(/[^0-9]/g, ''), 'currency formatter retains every source digit').toBe('123456789012345612');
    const schema = await api(request, 'GET', `/api/collection-definitions/${collection.name}`);
    expect(schema.status).toBe(200);
    const definitions = attributes(schema.body).fields;
    const computed = Array.isArray(definitions) ? definitions.filter(isRecord).filter(f => ['total', 'ratio'].includes(String(f.name))) : [];
    expect(computed.length).toBe(2);
    expect(computed.every(f => f.computed === true && f.returnType === 'NUMBER' && (f.operators === undefined || (Array.isArray(f.operators) && f.operators.length === 0))), 'actual metadata excludes computed query operators').toBe(true);
    expect((await api(request, 'GET', `/api/${collection.name}?sort=total`)).status).toBe(400);
    expect((await api(request, 'GET', `/api/${collection.name}?filter[total][eq]=3703703670370368.36`)).status).toBe(400);
  });
});
