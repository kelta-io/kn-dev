/** P8.13 extraction: conditional fields in the record form (specs/p8/13-conditional-fields.md R17–R19). Not a deployed pass. */
import { api, expect, test } from '../../support/ui';
import { RecordFormPage } from '../../support/pages';
import { forSlice } from '../../support/slices';

const FIELDS = [
  { name: 'country', displayName: 'Country', type: 'STRING' },
  { name: 'ssn', displayName: 'SSN', type: 'STRING', required: true, applicableWhen: "country = 'US'" },
  { name: 'nhsNumber', displayName: 'NHS number', type: 'STRING', applicableWhen: "country = 'GB'" },
];
const ACCESS = { recordAccess: { canRead: true, canCreate: true, canEdit: true } };

test.describe('P8.13 conditional fields in forms', forSlice('p8/13'), () => {
  test('a field follows its controller and is left out of a create', async ({ page, data }) => {
    const collection = await data.defineCollection({ fields: FIELDS }, ACCESS);
    const form = new RecordFormPage(page);
    await form.gotoNew(collection.name);
    const ssn = page.getByTestId('field-ssn');
    const nhs = page.getByTestId('field-nhsNumber');
    await expect(ssn).toHaveCount(0);
    await expect(nhs).toHaveCount(0);

    await form.fill('country', 'US');
    await expect(ssn).toBeVisible();
    await expect(nhs).toHaveCount(0);
    await form.fill('ssn', '123-45-6789');

    await form.fill('country', 'GB');
    await expect(ssn).toHaveCount(0);
    await expect(nhs).toBeVisible();
    await form.fill('nhsNumber', '9434765919');

    const sent = page.waitForRequest((r) => r.method() === 'POST' && new URL(r.url()).pathname.endsWith(`/api/${collection.name}`));
    await form.saveButton.click();
    const attributes = ((await sent).postDataJSON() as { data: { attributes: Record<string, unknown> } }).data.attributes;
    expect(attributes).toMatchObject({ country: 'GB', nhsNumber: '9434765919' });
    expect(attributes).not.toHaveProperty('ssn');
  });

  test('a field that stops applying is cleared on save, with a notice', async ({ page, request, data }) => {
    const collection = await data.defineCollection({ fields: FIELDS }, ACCESS);
    const id = await data.createRecord(collection, { country: 'US', ssn: '123-45-6789' });
    const form = new RecordFormPage(page);
    await form.gotoEdit(collection.name, id);
    await expect(page.getByTestId('field-ssn')).toBeVisible();

    await form.fill('country', 'GB');
    await expect(page.getByTestId('field-ssn')).toHaveCount(0);
    await expect(form.formFields.getByText('SSN no longer applies and will be cleared')).toBeVisible();

    const answer = page.waitForResponse((r) => r.request().method() === 'PATCH' && new URL(r.url()).pathname.endsWith(`/api/${collection.name}/${id}`));
    await form.saveButton.click();
    const response = await answer;
    expect(response.status()).toBe(200);
    const body = response.request().postDataJSON() as { data: { attributes: Record<string, unknown> } };
    expect(body.data.attributes).toMatchObject({ country: 'GB', ssn: null });

    const stored = await api(request, 'GET', `/api/${collection.name}/${id}`);
    expect(stored.status).toBe(200);
    expect((stored.body.data as { attributes: Record<string, unknown> }).attributes).toMatchObject({ country: 'GB', ssn: null });
  });
});
