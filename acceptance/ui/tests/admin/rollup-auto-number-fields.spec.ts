/** P2.27 extraction: an admin adds rollup and auto-number fields in the field dialog. Not a deployed pass. */
import { api, expect, isRecord, test } from '../../support/ui';
import { CollectionDetailPage } from '../../support/pages';
import { forSlice } from '../../support/slices';

test.describe('P2.27 rollup and auto-number fields', forSlice('p2/27'), () => {
  test('an admin adds a rollup and an auto-number field and sees them work', async ({ page, request, data }) => {
    const access = { recordAccess: { canRead: true, canCreate: true } };
    const parent = await data.defineCollection({ fields: [{ name: 'title', displayName: 'Title', type: 'STRING' }] }, access);
    const child = await data.defineCollection({ fields: [
      { name: 'amount', displayName: 'Amount', type: 'INTEGER' },
      { name: 'owner', displayName: 'Owner', type: 'MASTER_DETAIL', referenceTarget: parent.name },
    ] }, access);
    const detail = new CollectionDetailPage(page);
    await detail.goto(parent.id);

    await detail.addFieldButton.click();
    let dialog = page.getByTestId('field-dialog');
    await dialog.getByTestId('field-dialog-name').fill('total');
    await dialog.getByTestId('field-dialog-display-name').fill('Total');
    await dialog.getByTestId('field-dialog-type').selectOption('ROLLUP_SUMMARY');
    await dialog.getByTestId('rollup-child-collection').selectOption(child.name);
    await dialog.getByTestId('rollup-relationship-field').selectOption('owner');
    await dialog.getByTestId('rollup-function').selectOption('SUM');
    await dialog.getByTestId('rollup-field').selectOption('amount');
    await dialog.getByRole('button', { name: /^add field$/i }).click();
    await expect(dialog.getByText('Field saved.')).toBeVisible();

    await detail.addFieldButton.click();
    dialog = page.getByTestId('field-dialog');
    await dialog.getByTestId('field-dialog-name').fill('code');
    await dialog.getByTestId('field-dialog-display-name').fill('Code');
    await dialog.getByTestId('field-dialog-type').selectOption('AUTO_NUMBER');
    await dialog.getByTestId('auto-number-prefix').fill('ORD-');
    await dialog.getByTestId('auto-number-padding').fill('3');
    await dialog.getByRole('button', { name: /^add field$/i }).click();
    await expect(dialog.getByText('Field saved.')).toBeVisible();

    const id = await data.createRecord(parent, { title: 'First' });
    const line = await api(request, 'POST', `/api/${child.name}`, { data: { type: child.name, attributes: { amount: 4 },
      relationships: { owner: { data: { type: parent.name, id } } } } });
    expect(line.status, JSON.stringify(line.body)).toBe(201);
    const read = await api(request, 'GET', `/api/${parent.name}/${id}`);
    const attributes = isRecord(read.body.data) && isRecord(read.body.data.attributes) ? read.body.data.attributes : {};
    expect(attributes).toMatchObject({ total: 4, code: 'ORD-001' });

    // The rollup reads the child, so kn-core refuses the child's delete (409 IN_USE, spec p2/08),
    // and the child's master-detail holds the parent: the fixture's cleanup can delete neither
    // until the rollup field is gone.
    const fields = await api(request, 'GET', `/api/fields?filter[collectionId][eq]=${parent.id}&page[size]=100`);
    const total = (Array.isArray(fields.body.data) ? fields.body.data : [])
      .filter(isRecord)
      .find((field) => isRecord(field.attributes) && field.attributes.name === 'total');
    expect(total, 'the rollup field').toBeDefined();
    const removed = await api(request, 'DELETE', `/api/fields/${String(total?.id)}?confirmDestructive=true`);
    expect(removed.status, 'delete the rollup field').toBe(204);
  });
});
