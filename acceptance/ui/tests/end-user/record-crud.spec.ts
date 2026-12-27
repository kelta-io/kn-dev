/**
 * Kelta Next suite for `acceptance/ui/end-user/` (spec 11 R21–R24, C10). Ports gate cases
 * 26–30 of kn-acceptance `ui/tests/end-user/record-crud.spec.ts` with the same titles, plus the
 * conflict prompt. Inline edit needs no page layout here (spec C10): the reference seeds one.
 * Status: not yet run. Environment: see ../../support/ui.ts.
 */
import { SLUG, confirmDialog, expect, requireSlices, test } from '../../support/ui';
import { RecordDetailPage, RecordFormPage } from '../../support/pages';
import { forSlice } from '../../support/slices';

test.describe('Record CRUD', () => {
  requireSlices('07');

  test('creates a new record via form', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true, canCreate: true});

    const form = new RecordFormPage(page);
    await form.gotoNew(collection.name);
    await expect(form.formFields).toBeVisible();
    await form.fill('title', `Record ${Date.now()}`);
    await form.saveButton.click();

    await page.waitForURL(new RegExp(`/app/o/${collection.name}/(?!new)[^/]+$`));
    await expect(new RecordDetailPage(page).fieldValues).toBeVisible();
  });

  test('views record detail page', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true, canCreate: true});
    const id = await data.createRecord(collection, { title: `Detail ${Date.now()}` });

    const detail = new RecordDetailPage(page);
    await detail.goto(collection.name, id);

    await expect(detail.fieldValues).toBeVisible();
    await expect(detail.editButton).toBeVisible();
    await expect(detail.moreActions).toBeVisible();
  });

  test('edits an existing record', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true, canCreate: true, canEdit: true});
    const id = await data.createRecord(collection, { title: `Edit ${Date.now()}` });
    const updated = `Updated ${Date.now()}`;

    const form = new RecordFormPage(page);
    await form.gotoEdit(collection.name, id);
    await expect(form.formFields).toBeVisible();
    await form.fill('title', updated);
    await form.saveButton.click();

    await page.waitForURL(new RegExp(`/app/o/${collection.name}/${id}$`));
    await expect(new RecordDetailPage(page).fieldValues).toContainText(updated);
  });

  test('inline field edit commits and stays on the detail page', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true, canCreate: true, canEdit: true});
    const id = await data.createRecord(collection, { title: `Inline ${Date.now()}` });

    const detail = new RecordDetailPage(page);
    await detail.goto(collection.name, id);

    const updated = `Inline Updated ${Date.now()}`;
    await page.getByTestId('inline-field-title').first().click();
    const input = page.getByRole('textbox', { name: 'Title' });
    await input.fill(updated);
    const patched = page.waitForRequest((req) => req.method() === 'PATCH' && req.url().endsWith(`/api/${collection.name}/${id}`));
    await input.press('Enter');

    // One field, with If-Match (spec R23).
    const request = await patched;
    expect(request.headers()['if-match']).toBeTruthy();
    expect(Object.keys((request.postDataJSON() as { data: { attributes: object } }).data.attributes)).toEqual(['title']);
    await expect(page.getByTestId('inline-field-title').first()).toContainText(updated);
    expect(page.url()).toContain(`/${SLUG}/app/o/${collection.name}/${id}`);
  });

  test('deletes a record with confirmation', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true, canCreate: true, canDelete: true});
    const id = await data.createRecord(collection, { title: `Delete ${Date.now()}` });

    const detail = new RecordDetailPage(page);
    await detail.goto(collection.name, id);
    await detail.delete();
    await confirmDialog(page);

    await page.waitForURL(new RegExp(`/app/o/${collection.name}$`));
  });

  test('a concurrent edit opens the conflict prompt', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true, canCreate: true, canEdit: true});
    const id = await data.createRecord(collection, { title: 'Before' });

    const form = new RecordFormPage(page);
    await form.gotoEdit(collection.name, id);
    // Someone else saves first: the form's ETag is now stale.
    await data.patchRecord(collection, id, { title: 'Theirs' });
    await form.fill('title', 'Mine');
    await form.saveButton.click();

    const prompt = page.getByTestId('record-conflict-dialog');
    await expect(prompt).toBeVisible();
    await prompt.getByRole('button', { name: 'Keep editing' }).click();
    await expect(page.getByTestId('field-title')).toHaveValue('Mine');

    await form.saveButton.click();
    await prompt.getByRole('button', { name: 'Reload latest' }).click();
    await expect(page.getByTestId('field-title')).toHaveValue('Theirs');
  });
});

test.describe('P8.36 the form bar', forSlice('p8/36'), () => {
  // R45, WCAG 2.4.11.
  test('Save stays in view and never covers the focused input', async ({ page, data }) => {
    const names = Array.from({ length: 30 }, (_, index) => `field${index}`);
    const collection = await data.defineCollection({ displayField: names[0], fields: names.map((name) => ({ name, displayName: name, type: 'STRING' })) },
      { recordAccess: { canRead: true, canCreate: true } });
    for (const width of [1280, 390]) {
      await page.setViewportSize({ width, height: 700 });
      const form = new RecordFormPage(page);
      await form.gotoNew(collection.name);
      await expect(form.saveButton).toBeInViewport({ ratio: 1 });
      await page.getByTestId(`field-${names[0]}`).focus();
      for (let step = 1; step < names.length; step += 1) {
        await page.keyboard.press('Tab');
        const covered = await page.evaluate(() => {
          const input = document.activeElement?.getBoundingClientRect();
          const bar = document.querySelector('[data-testid="save-button"]')?.parentElement?.getBoundingClientRect();
          return input === undefined || bar === undefined || (input.bottom > bar.top && input.top < bar.bottom) || input.bottom > window.innerHeight;
        });
        expect(covered, `${width} px, Tab ${step}`).toBe(false);
      }
      await expect(form.saveButton).toBeInViewport({ ratio: 1 });
    }
  });
});
