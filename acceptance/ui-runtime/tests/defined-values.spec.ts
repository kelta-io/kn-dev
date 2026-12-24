/** P10.11 R36: a published view renders editable and read-only defined values. */
import { api, createView, definition, dropView, expect, path, required, resource, signIn, test, type Json } from '../support/runtime';
import { forSlice } from '../support/slices';
import { createCollection, createRecord, createRow, dropCollection } from '../support/config';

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


test('a generic record form follows the country and reopens the pinned values', forSlice('p10/11'), async ({ page, request }) => {
  const owner = await createCollection(request, [
    { name: 'country', type: 'STRING' },
    { name: 'details', type: 'DEFINED_VALUES', fieldTypeConfig: { select: { country: 'country' }, fallback: 'none' } },
  ], { canRead: true, canCreate: true, canEdit: true, canDelete: true });
  const post = async (type: string, attributes: Json, relationships: Json) => {
    const made = await api(request, 'POST', `/api/${type}`, { data: { type, attributes, relationships } });
    expect(made.status, JSON.stringify(made.body)).toBe(201);
    return String(resource(made.body).id);
  };
  const form = (id?: string) => definition([{
    kind: 'component', id: 'record', type: 'kn.record-form', componentVersion: '1.5.0',
    props: { collection: owner.name, ...(id === undefined ? {} : { id }) }, slots: {}, events: {},
  }]);
  const views: string[] = [];
  try {
    const sets: Record<string, string> = {};
    for (const [country, key, label] of [['DE', 'taxId', 'German tax ID'], ['FR', 'siret', 'French SIRET']]) {
      const set = await post('field-definition-sets', { effectiveFrom: '2020-01-01', selector: { country } }, {
        field: { data: { type: 'fields', id: owner.fields?.details } },
      });
      await post('field-definitions', { key, label, itemType: 'STRING', required: true }, {
        set: { data: { type: 'field-definition-sets', id: set } },
      });
      const published = await api(request, 'POST', `/api/field-definition-sets/${set}/_publish`, {});
      expect(published.status, JSON.stringify(published.body)).toBe(200);
      sets[country] = set;
    }
    const create = await createView(request, form());
    views.push(create.id);
    await signIn(page);
    await page.goto(path(create.name));
    const country = page.getByTestId('field-country');
    await country.fill('DE');
    await page.getByLabel('German tax ID').fill('DE-42');
    await country.fill('FR');
    await expect(page.getByLabel('German tax ID')).toHaveCount(0);
    await page.getByLabel('French SIRET').fill('FR-18');
    const saved = page.waitForResponse((response) => response.request().method() === 'POST'
      && new URL(response.url()).pathname.endsWith(`/api/${owner.name}`));
    await page.getByTestId('save-button').click();
    const response = await saved;
    const body = await response.json();
    expect(response.status(), JSON.stringify(body)).toBe(201);
    const row = resource(body);
    expect(row.attributes).toMatchObject({ details: { set: sets.FR, values: { siret: 'FR-18' } } });
    expect((row.attributes as Json).details).toEqual({ set: sets.FR, values: { siret: 'FR-18' } });
    const edit = await createView(request, form(String(row.id)));
    views.push(edit.id);
    await page.goto(path(edit.name));
    await expect(page.getByLabel('French SIRET')).toHaveValue('FR-18');
    await expect(page.getByLabel('German tax ID')).toHaveCount(0);
  } finally {
    for (const id of views) await dropView(request, id);
    await dropCollection(request, owner, true);
  }
});


test('the generic record detail formats values using the pinned definition set', forSlice('p10/11'), async ({ page, request }) => {
  const owner = await createCollection(request, [
    { name: 'country', type: 'STRING' },
    { name: 'details', type: 'DEFINED_VALUES', fieldTypeConfig: { select: { country: 'country' } } },
  ], { canRead: true, canCreate: true, canEdit: true, canDelete: true });
  const publish = async (label: string, effectiveFrom: string) => {
    const set = await createRow(request, '/api/field-definition-sets', 'field-definition-sets',
      { effectiveFrom, selector: { country: 'DE' } }, {
        field: { data: { type: 'fields', id: owner.fields?.details } },
      });
    const definitions = [
      { key: 'tier', label: 'Tax category', itemType: 'PICKLIST', order: 1, options: [{ value: 'reduced', label }] },
      { key: 'active', label: 'Registered', itemType: 'BOOLEAN', order: 2 },
      { key: 'rate', label: 'Rate', itemType: 'INTEGER', order: 3 },
      { key: 'supplement', label: 'Supplement', itemType: 'STRING', order: 4, visibleWhen: { key: 'active', op: 'eq', value: false } },
    ];
    for (const attributes of definitions) {
      await createRow(request, '/api/field-definitions', 'field-definitions', { group: 'Tax details', ...attributes }, {
        set: { data: { type: 'field-definition-sets', id: set } },
      });
    }
    const result = await api(request, 'POST', `/api/field-definition-sets/${set}/_publish`, {});
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    return set;
  };
  try {
    const old = await publish('Reduced rate at filing', '2020-01-01');
    const id = await createRecord(request, owner.name, {
      country: 'DE', details: { values: { tier: 'reduced', active: true, rate: 42 } },
    });
    const retired = await api(request, 'PATCH', `/api/field-definition-sets/${old}`, {
      data: { type: 'field-definition-sets', id: old, attributes: { status: 'retired', effectiveTo: '2021-12-31' } },
    });
    expect(retired.status, JSON.stringify(retired.body)).toBe(200);
    await publish('Current reduced rate', '2022-01-01');
    // The header shows the collection's key fields, and none unless they are named (spec p8/23 R8).
    const keyed = await api(request, 'PATCH', `/api/collections/${owner.id}`, {
      data: { type: 'collections', id: owner.id, attributes: { keyFields: ['details'] } },
    }, { timeout: 30_000 });
    expect(keyed.status, JSON.stringify(keyed.body)).toBe(200);

    await signIn(page);
    await page.goto(`/${required('UI_TENANT_SLUG')}/app/o/${owner.name}/${id}`);
    const defined = page.getByTestId('inline-field-details').getByTestId('kn-defined-values');
    await expect(defined).toHaveAttribute('data-set', old);
    await expect(page.getByTestId('record-header-highlights').getByText('Reduced rate at filing', { exact: true })).toBeVisible();
    const group = defined.getByTestId('kn-defined-values-group');
    await expect(group.getByText('Tax details', { exact: true })).toBeVisible();
    await expect(group.locator('dt')).toHaveText(['Tax category', 'Registered', 'Rate']);
    await expect(group.locator('dd')).toHaveText(['Reduced rate at filing', 'Yes', '42']);
    await expect(defined.getByText('Current reduced rate', { exact: true })).toHaveCount(0);
    await expect(defined.getByTestId('kn-defined-values-control')).toHaveCount(0);
  } finally {
    await dropCollection(request, owner, true);
  }
});
