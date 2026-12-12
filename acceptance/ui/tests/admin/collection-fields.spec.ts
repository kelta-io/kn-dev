/**
 * Kelta Next suite for `acceptance/ui/admin/` (spec 11 R19). Ports gate cases 23–25 of
 * kn-acceptance `ui/tests/admin/collections/collection-fields.spec.ts` with the same titles,
 * plus the field editor. Field names are read from cell 0 of each row (the reference reads
 * cell 1, after a drag handle).
 * Status: not yet run. Environment: see ../../support/ui.ts.
 */
import { SLUG, api, dialog, expect, isRecord, requireSlices, test } from '../../support/ui';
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

    await expect(dialog(page)).toHaveCount(0);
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

    const form = dialog(page);
    await expect(form.getByLabel('Name', { exact: true })).toBeDisabled();
    await expect(form.getByLabel('Type', { exact: true })).toBeDisabled();
    await expect(form.getByText('Cannot change after creation').first()).toBeVisible();
    await form.getByLabel('Display name').fill('Renamed Field');
    await form.getByRole('button', { name: 'Save' }).click();
    await expect(detail.fieldRows.filter({ hasText: 'locked_field' })).toContainText('Renamed Field');
  });
});
