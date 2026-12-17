/** P10.11 R36: a published view renders editable and read-only defined values. */
import { createView, definition, dropView, expect, path, signIn, test } from '../support/runtime';
import { forSlice } from '../support/slices';

test('a published view shows formatted values and follows item visibility', forSlice('p10/11'), async ({ page, request }) => {
  const set = {
    data: { type: 'field-definition-sets', id: 'tax-details' },
    included: [
      { type: 'field-definitions', id: 'category', attributes: {
        key: 'category', label: 'Tax category', itemType: 'PICKLIST', group: 'Tax', order: 1,
        options: [{ value: 'reduced', label: 'Reduced rate' }],
      } },
      { type: 'field-definitions', id: 'registered', attributes: {
        key: 'registered', label: 'Registered', itemType: 'BOOLEAN', group: 'Tax', order: 2,
      } },
      { type: 'field-definitions', id: 'taxId', attributes: {
        key: 'taxId', label: 'Tax ID', itemType: 'STRING', group: 'Tax', order: 3,
        visibleWhen: { key: 'registered', op: 'eq', value: true },
      } },
    ],
  };
  const control = (id: string, label: string, readOnly: boolean) => ({
    kind: 'component', id, type: 'kn.defined-values', componentVersion: '1.0.0',
    props: { state: 'details', definition: set, label, readOnly }, slots: {}, events: {},
  });
  const view = await createView(request, {
    ...definition([control('edit', 'Edit tax details', false), control('preview', 'Saved tax details', true)]),
    state: { details: {
      schema: {
        type: 'object', additionalProperties: false,
        properties: {
          category: { type: 'string', maxLength: 100 },
          registered: { type: 'boolean' },
          taxId: { type: 'string', maxLength: 100 },
        },
      },
      default: { category: 'reduced', registered: false },
    } },
  });
  try {
    await signIn(page);
    await page.goto(path(view.name));
    const edit = page.getByRole('group', { name: 'Edit tax details', exact: true });
    const preview = page.getByRole('group', { name: 'Saved tax details', exact: true });
    await expect(preview.getByText('Reduced rate')).toBeVisible();
    await expect(preview.getByTestId('kn-defined-values-control')).toHaveCount(0);
    await expect(edit.getByLabel('Tax ID')).toHaveCount(0);

    await edit.getByRole('switch', { name: 'Registered' }).click();
    await edit.getByLabel('Tax ID').fill('DE-42');
    await expect(preview.getByText('DE-42')).toBeVisible();
    await edit.getByRole('switch', { name: 'Registered' }).click();
    await expect(preview.getByText('DE-42')).toHaveCount(0);
    await expect(edit.getByLabel('Tax ID')).toHaveCount(0);
  } finally {
    await dropView(request, view.id);
  }
});
