/**
 * Kelta Next suite for `acceptance/ui/admin/` (spec 11 R19). Ports gate cases 23–25 of
 * kn-acceptance `ui/tests/admin/collections/collection-fields.spec.ts` with the same titles,
 * plus the field editor. Field names are read from cell 0 of each row (the reference reads
 * cell 1, after a drag handle).
 * Status: not yet run. Environment: see ../../support/ui.ts.
 */
import type { Page } from '@playwright/test';
import { SLUG, api, expect, isRecord, requireSlices, tenantPath, test } from '../../support/ui';
import { forSlice } from '../../support/slices';
import { CollectionDetailPage, CollectionsListPage, fillFieldDialog } from '../../support/pages';

test.describe('Collection Fields', () => {
  requireSlices('07');

  test('displays fields on collection detail page', async ({ page, data }) => {
    const collection = await data.defineCollection({}, {deferRecordRouteUntilAuthorized: true});
    await data.addField(collection, { name: 'test_field', displayName: 'Test Field', type: 'STRING' });

    const detail = new CollectionDetailPage(page);
    await detail.goto(collection.id);

    expect(await detail.fieldNames()).toContain('test_field');
  });

  test('shows field types correctly', async ({ page, data }) => {
    const collection = await data.defineCollection({
      fields: [
        { name: 'string_field', displayName: 'String Field', type: 'STRING' },
        { name: 'number_field', displayName: 'Number Field', type: 'DOUBLE' },
        { name: 'boolean_field', displayName: 'Boolean Field', type: 'BOOLEAN' },
      ],
    }, {deferRecordRouteUntilAuthorized: true});

    const detail = new CollectionDetailPage(page);
    await detail.goto(collection.id);

    const names = await detail.fieldNames();
    expect(names).toEqual(expect.arrayContaining(['string_field', 'number_field', 'boolean_field']));
    // Each row shows its type's display name. (review 2026-11-01, finding 13) A `field-types`
    // record's natural key is `key` (spec 03), and every Phase 1 type has a display name.
    const types = await api(page.request, 'GET', '/api/field-types?page[size]=100');
    const rows = Array.isArray(types.body.data) ? types.body.data.filter(isRecord) : [];
    for (const [field, type] of [
      ['string_field', 'STRING'],
      ['number_field', 'DOUBLE'],
      ['boolean_field', 'BOOLEAN'],
    ] as const) {
      const record = rows.find((row) => isRecord(row.attributes) && row.attributes.key === type);
      const label = isRecord(record?.attributes) ? record.attributes.displayName : undefined;
      expect(typeof label, `field-types ${type} has a displayName`).toBe('string');
      await expect(detail.fieldRows.filter({ hasText: field })).toContainText(String(label));
    }
  });

  test('navigates to collection detail from collections list', async ({ page, data }) => {
    await data.defineCollection({}, {deferRecordRouteUntilAuthorized: true});

    const list = new CollectionsListPage(page);
    await list.goto();
    await list.waitForRows();
    await list.row(0).click();

    await expect(new CollectionDetailPage(page).container).toBeVisible();
    await expect(page).toHaveURL(new RegExp(`/${SLUG}/collections/.+`));
  });

  test('adds a field from the detail page', async ({ page, data }) => {
    const collection = await data.defineCollection({}, {deferRecordRouteUntilAuthorized: true});
    const detail = new CollectionDetailPage(page);
    await detail.goto(collection.id);

    await detail.addFieldButton.click();
    await fillFieldDialog(page, { name: 'added_field', displayName: 'Added Field', type: 'STRING' });

    await expect(page.getByTestId('field-dialog').getByText('Field saved.')).toBeVisible();
    expect(await detail.fieldNames()).toContain('added_field');
  });

  test('name and type are locked when editing a field', async ({ page, data }) => {
    const collection = await data.defineCollection({
      fields: [{ name: 'locked_field', displayName: 'Locked Field', type: 'STRING' }],
    }, {deferRecordRouteUntilAuthorized: true});
    const detail = new CollectionDetailPage(page);
    await detail.goto(collection.id);
    const names = await detail.fieldNames();

    await page.getByTestId(`edit-field-button-${names.indexOf('locked_field')}`).click();

    const form = page.getByTestId('field-dialog');
    await expect(form.getByLabel('Name', { exact: true })).toBeDisabled();
    await expect(form.getByLabel('Type', { exact: true })).toBeDisabled();
    await expect(form.getByText('Cannot change after creation').first()).toBeVisible();
    await form.getByLabel('Display name').fill('Renamed Field');
    await form.getByRole('button', { name: 'Save' }).click();
    await expect(detail.fieldRows.filter({ hasText: 'locked_field' })).toContainText('Renamed Field');
  });
});

// Spec p8/36 R16-R20: the fields and the editor side by side.
test.describe('Collection Fields workbench', forSlice('p8/36'), () => {
  requireSlices('07');
  const fields = [
    { name: 'alpha', displayName: 'Alpha', type: 'STRING' },
    { name: 'beta', displayName: 'Beta', type: 'STRING' },
    { name: 'gamma', displayName: 'Gamma', type: 'STRING' },
  ];
  const panel = (page: Page) => page.getByTestId('field-dialog');
  const editButton = (page: Page, name: string) => page.getByRole('button', { name: `Edit ${name}`, exact: true });

  test('editing beside the list', async ({ page, data }) => {
    const collection = await data.defineCollection({ fields }, { deferRecordRouteUntilAuthorized: true });
    const detail = new CollectionDetailPage(page);
    await detail.goto(collection.id);
    await expect(page.getByTestId('field-panel-empty')).toBeVisible();
    await editButton(page, 'beta').click();
    await expect(page.getByRole('dialog')).toHaveCount(0);
    await expect(detail.fieldsTable).toBeVisible();
    await panel(page).getByLabel('Display name').fill('Beta two');
    await panel(page).getByRole('button', { name: 'Save' }).click();
    await expect(panel(page).getByText('Field saved.')).toBeVisible();
    await expect(panel(page).getByLabel('Display name')).toHaveValue('Beta two');
    await expect(detail.fieldRows.filter({ hasText: 'beta' })).toContainText('Beta two');
  });

  test('a changed field asks before leaving', async ({ page, data }) => {
    const collection = await data.defineCollection({ fields }, { deferRecordRouteUntilAuthorized: true });
    await new CollectionDetailPage(page).goto(collection.id);
    await editButton(page, 'alpha').click();
    await panel(page).getByLabel('Display name').fill('Changed');
    await editButton(page, 'beta').click();
    const question = page.getByRole('alertdialog');
    await question.getByRole('button', { name: 'Keep editing' }).click();
    await expect(panel(page).getByLabel('Display name')).toHaveValue('Changed');
    await editButton(page, 'beta').click();
    await question.getByRole('button', { name: 'Discard' }).click();
    await expect(panel(page).getByLabel('Display name')).toHaveValue('Beta');
  });

  test('the address opens a field', async ({ page, data }) => {
    const collection = await data.defineCollection({ fields }, { deferRecordRouteUntilAuthorized: true });
    const detail = new CollectionDetailPage(page);
    await detail.goto(collection.id);
    await editButton(page, 'gamma').click();
    await expect(page).toHaveURL(/[?&]field=gamma\b/);
    await page.reload();
    await expect(panel(page).getByLabel('Name', { exact: true })).toHaveValue('gamma');
    // An audit field and an unknown name open nothing.
    for (const name of ['createdAt', 'nothing']) {
      await page.goto(tenantPath(`/collections/${collection.id}?field=${name}`));
      await expect(detail.fieldsTable).toBeVisible();
      await expect(panel(page)).toHaveCount(0);
    }
  });

  test('below 1024 px the dialog opens', async ({ page, data }) => {
    const collection = await data.defineCollection({ fields }, { deferRecordRouteUntilAuthorized: true });
    await page.setViewportSize({ width: 1000, height: 800 });
    await new CollectionDetailPage(page).goto(collection.id);
    await editButton(page, 'alpha').click();
    await expect(page.getByRole('dialog').getByLabel('Name', { exact: true })).toHaveValue('alpha');
  });

  test("reorder by keyboard changes the form's order", async ({ page, data }) => {
    const collection = await data.defineCollection({ fields }, { recordAccess: { canRead: true, canCreate: true } });
    const detail = new CollectionDetailPage(page);
    await detail.goto(collection.id);
    await page.getByRole('button', { name: 'Move gamma', exact: true }).focus();
    for (const key of ['Space', 'ArrowUp', 'ArrowUp', 'Space']) await page.keyboard.press(key);
    const order = async () => (await detail.fieldNames()).filter((name) => ['alpha', 'beta', 'gamma'].includes(name));
    await expect.poll(order).toEqual(['gamma', 'alpha', 'beta']);
    // The stored order: each moved field is one write, so wait for the last one before a new load.
    await expect
      .poll(async () => {
        const stored = await api(page.request, 'GET', `/api/fields?filter[collectionId][eq]=${collection.id}&sort=fieldOrder&page[size]=100`);
        const names = (Array.isArray(stored.body.data) ? stored.body.data : []).filter(isRecord).map((row) => (isRecord(row.attributes) ? row.attributes.name : ''));
        return names.filter((name) => ['alpha', 'beta', 'gamma'].includes(String(name)));
      })
      .toEqual(['gamma', 'alpha', 'beta']);
    await detail.goto(collection.id);
    expect(await order()).toEqual(['gamma', 'alpha', 'beta']);
    await page.goto(tenantPath(`/app/o/${collection.name}/new`));
    const inputs = page.getByTestId('form-fields').locator('[data-testid="field-alpha"], [data-testid="field-beta"], [data-testid="field-gamma"]');
    await expect
      .poll(() => inputs.evaluateAll((all) => all.map((input) => input.getAttribute('data-testid'))))
      .toEqual(['field-gamma', 'field-alpha', 'field-beta']);
  });

  test('record page and record form are links in the tab row', async ({ page, data }) => {
    const collection = await data.defineCollection({ fields }, { deferRecordRouteUntilAuthorized: true });
    await new CollectionDetailPage(page).goto(collection.id);
    await expect(page.getByRole('tab')).toHaveText(['Fields', 'Validation rules']);
    await expect(page.getByRole('link', { name: 'Record form' })).toHaveAttribute('href', new RegExp(`/collections/${collection.id}/record-form$`));
    await page.getByRole('link', { name: 'Record page' }).click();
    await expect(page).toHaveURL(new RegExp(`/collections/${collection.id}/record-page$`));
  });
});
