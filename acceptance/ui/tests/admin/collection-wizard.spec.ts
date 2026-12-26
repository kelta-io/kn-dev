/**
 * Kelta Next suite for `acceptance/ui/admin/` (spec 11 R18, C9). Ports gate cases 17–22
 * of kn-acceptance `ui/tests/admin/collections/collection-wizard.spec.ts` with the same titles.
 * Differences (spec C9): three steps (Basics, Fields, Review; no Authorization step until kn-dev
 * spec p2/04 adds it between Fields and Review, which `nextToReview` passes through), the
 * current step is read from `aria-current="step"`, and Create sends one `POST /api/collection-definitions` call, with
 * (review 2026-11-01, finding 20) the display field chosen on Review.
 * Status: not yet run. Environment: see ../../support/ui.ts.
 */
import { SLUG, expect, requireSlices, test, uniqueName } from '../../support/ui';
import { CollectionWizardPage, CollectionsListPage } from '../../support/pages';

test.describe('Collection Wizard', () => {
  requireSlices('07');

  test('opens collection creation wizard', async ({ page }) => {
    const list = new CollectionsListPage(page);
    await list.goto();
    await list.createButton.click();

    await expect(new CollectionWizardPage(page).container).toBeVisible();
  });

  test('progresses through wizard steps', async ({ page }) => {
    const wizard = new CollectionWizardPage(page);
    await wizard.goto();
    await expect.poll(() => wizard.currentStep()).toBe(1);

    await wizard.fillBasics({ displayName: 'Step Test Collection', name: 'step_test_collection' });
    await wizard.nextButton.click();
    await expect.poll(() => wizard.currentStep()).toBe(2);

    // Review is step 3, or 4 after the Authorization step (kn-dev spec p2/04 R15).
    await wizard.nextToReview();
    await expect(wizard.reviewName).toHaveText('step_test_collection');
    const review = await wizard.currentStep();
    expect([3, 4]).toContain(review);

    await wizard.backButton.click();
    await expect.poll(() => wizard.currentStep()).toBe(review - 1);
  });

  test('can select a template on fields step', async ({ page }) => {
    const wizard = new CollectionWizardPage(page);
    await wizard.goto();
    await wizard.fillBasics({ displayName: 'Template Test Collection', name: 'template_test_collection' });
    await wizard.nextButton.click();

    await page.getByTestId('wizard-template-custom').click();
    await expect(wizard.container).toBeVisible();
    await expect(wizard.noFields).toBeVisible();
  });

  test('fills in basic collection info', async ({ page }) => {
    const wizard = new CollectionWizardPage(page);
    await wizard.goto();

    await wizard.fillBasics({
      displayName: 'My Test Collection',
      name: 'my_test_collection',
      description: 'A collection created during e2e testing',
    });

    await expect(wizard.displayNameInput).toHaveValue('My Test Collection');
    await expect(wizard.nameInput).toHaveValue('my_test_collection');
    await expect(wizard.idPrefixInput).toHaveValue(/^[a-z]{3}$/);
    await expect(wizard.descriptionInput).toHaveValue('A collection created during e2e testing');
  });

  test('can add fields in wizard', async ({ page }) => {
    const wizard = new CollectionWizardPage(page);
    await wizard.goto();
    await wizard.fillBasics({ displayName: 'Fields Test Collection', name: 'fields_test_collection' });
    await wizard.nextButton.click();
    await expect(wizard.addFieldButton).toBeVisible();

    await wizard.addField({ name: 'test_field', displayName: 'Test Field', type: 'STRING' });

    await expect(wizard.fieldsTable).toBeVisible();
    await expect(page.locator('[data-testid^="wizard-field-row-"]')).toHaveCount(1);
  });

  test('completes wizard and creates collection', async ({ page, data }) => {
    const wizard = new CollectionWizardPage(page);
    await wizard.goto();
    const name = uniqueName('wizard');

    await wizard.fillBasics({ displayName: `Wizard ${name}`, name, description: 'Created by the wizard test' });
    await wizard.nextButton.click();
    await wizard.addField({ name: 'title', displayName: 'Title', type: 'STRING' });
    await wizard.nextToReview();

    await expect(wizard.reviewDisplayName).toBeVisible();
    await expect(wizard.reviewName).toHaveText(name);

    const defined = page.waitForResponse(
      (response) => response.request().method() === 'POST' && response.url().endsWith('/api/collection-definitions'),
    );
    await wizard.createButton.click();
    expect((await defined).status()).toBe(201);
    await data.track(name);

    await expect(page).toHaveURL(new RegExp(`/${SLUG}/collections`));
    await expect(page.getByTestId('collection-detail-page')).toBeVisible();
  });

  test('a refused definition shows each error at its field', async ({ page }) => {
    const wizard = new CollectionWizardPage(page);
    await wizard.goto();
    // The server's answer is faked: one error on the name, one on field 0 (spec 07 pointers).
    await page.route('**/api/collection-definitions', (route) =>
      route.fulfill({
        status: 400,
        contentType: 'application/vnd.api+json',
        body: JSON.stringify({
          errors: [
            { status: '400', code: 'VALIDATION_FAILED', detail: 'Name is taken', source: { pointer: '/data/attributes/name' } },
            {
              status: '400',
              code: 'VALIDATION_FAILED',
              detail: 'Field name is reserved',
              source: { pointer: '/data/attributes/fields/0/name' },
            },
          ],
        }),
      }),
    );
    await wizard.fillBasics({ displayName: 'Refused', name: 'acc_p111_refused' });
    await wizard.nextButton.click();
    await wizard.addField({ name: 'title', displayName: 'Title', type: 'STRING' });
    await wizard.nextToReview();
    await wizard.createButton.click();

    // Back on the basics step, with the name's error under the name and the field's in its row.
    await expect.poll(() => wizard.currentStep()).toBe(1);
    await expect(page.getByText('Name is taken')).toBeVisible();
    // (review 2026-11-01, finding 16) A server error never disables Next.
    await expect(wizard.nextButton).toBeEnabled();
    await wizard.nextButton.click();
    await expect(page.getByTestId('wizard-field-row-0')).toContainText('Field name is reserved');
  });

  test('a taken ID prefix is reported at its input without resubmitting', async ({ page }) => {
    const wizard = new CollectionWizardPage(page);
    await wizard.goto();
    let submissions = 0;
    await page.route('**/api/collection-definitions', (route) => {
      submissions += 1;
      return route.fulfill({
        status: 409,
        contentType: 'application/vnd.api+json',
        body: JSON.stringify({
          errors: [{ status: '409', code: 'UNIQUE_VIOLATION', detail: 'ID prefix is taken',
            source: { pointer: '/data/attributes/idPrefix' } }],
        }),
      });
    });
    await wizard.fillBasics({ displayName: 'Prefix collision', name: uniqueName('prefix') });
    await expect(wizard.idPrefixInput).toHaveValue(/^[a-z]{3}$/);
    const prefix = await wizard.idPrefixInput.inputValue();
    await wizard.nextButton.click();
    await wizard.nextToReview();
    await expect(wizard.reviewIdPrefix).toHaveText(prefix);
    await wizard.createButton.click();
    await expect.poll(() => wizard.currentStep()).toBe(1);
    await expect(page.getByText('ID prefix is taken')).toBeVisible();
    await expect(wizard.idPrefixInput).toHaveValue(prefix);
    expect(submissions).toBe(1);
    await wizard.idPrefixInput.fill('A12');
    await expect(wizard.nextButton).toBeDisabled();
    await expect(page.getByText('ID prefix is taken')).not.toBeVisible();
  });

  test('the display field is sent in the definition', async ({ page, data }) => {
    // (review 2026-11-01, finding 20) Review offers the text fields; the first one is the default.
    const wizard = new CollectionWizardPage(page);
    await wizard.goto();
    const name = uniqueName('display');
    await wizard.fillBasics({ displayName: `Display ${name}`, name });
    await expect(wizard.idPrefixInput).toHaveValue(/^[a-z]{3}$/);
    const prefix = await wizard.idPrefixInput.inputValue();
    await wizard.nextButton.click();
    await wizard.addField({ name: 'amount', displayName: 'Amount', type: 'DOUBLE' });
    await wizard.addField({ name: 'label', displayName: 'Label', type: 'STRING' });
    await wizard.addField({ name: 'title', displayName: 'Title', type: 'STRING' });
    await wizard.nextToReview();

    await expect(wizard.reviewIdPrefix).toHaveText(prefix);
    await expect(wizard.displayFieldSelect).toHaveValue('label');
    const options = await wizard.displayFieldSelect.locator('option').evaluateAll((items) =>
      items.map((item) => (item as HTMLOptionElement).value),
    );
    expect(options.sort()).toEqual(['label', 'title']);
    await wizard.displayFieldSelect.selectOption('title');

    const defined = page.waitForRequest(
      (req) => req.method() === 'POST' && req.url().endsWith('/api/collection-definitions'),
    );
    await wizard.createButton.click();
    const body = (await defined).postDataJSON() as { data: { attributes: { displayField?: unknown; idPrefix?: unknown } } };
    expect(body.data.attributes.displayField).toBe('title');
    expect(body.data.attributes.idPrefix).toBe(prefix);
    await expect(page.getByTestId('collection-detail-page')).toBeVisible();
    await data.track(name);
  });
});
