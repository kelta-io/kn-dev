/**
 * P2.04 — the profile pages and the wizard's Authorization step (spec:
 * kn-dev/specs/p2/04-profiles-permissions.md → The shell; R13, R15, R16, C5, C6). Ports the jobs
 * of kn-acceptance `ui/tests/admin/security/profiles.spec.ts`, `profile-detail.spec.ts` and the
 * wizard's step, by role and accessible name (the editor's markup is Kelta Next's own).
 *
 * Kelta Next only. Status (2026-11-02): run on a local stack, all passed (spec §9). Every case is tagged
 * `@p2-04` and skips until slice p2/04 is built (`forSlice('p2/04')`, ../../support/slices.ts).
 * Environment: see ../../support/ui.ts.
 */
import type { APIRequestContext, Page } from '@playwright/test';

import { api, expect, isRecord, requireSlices, tenantPath, test, waitForContentReady } from '../../support/ui';
import { CollectionWizardPage } from '../../support/pages';
import { forSlice } from '../../support/slices';

function randomName(prefix: string): string {
  return `${prefix} ${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
}

/** The id of the profile named `name`, through the API. */
async function profileIdOf(request: APIRequestContext, name: string): Promise<string> {
  const rowsNamed = async (): Promise<Record<string, unknown>[]> => {
    const reply = await api(request, 'GET', `/api/profiles?filter[name][eq]=${encodeURIComponent(name)}`);
    return Array.isArray(reply.body.data) ? reply.body.data.filter(isRecord) : [];
  };
  // The page saves asynchronously: the profile shows once the save has been answered.
  await expect.poll(async () => (await rowsNamed()).length, { message: `one profile named ${name}` }).toBe(1);
  return String((await rowsNamed())[0].id);
}

/** Rows of a grant collection for one profile, through the API. */
async function grantsOf(request: APIRequestContext, collection: string, profile: string): Promise<Record<string, unknown>[]> {
  const reply = await api(request, 'GET', `/api/${collection}?filter[profileId][eq]=${profile}&page[size]=200`);
  expect(reply.status, reply.text).toBe(200);
  // spec p2/40: a reference is a relationship, so its id is merged in under the field's name
  return (Array.isArray(reply.body.data) ? reply.body.data.filter(isRecord) : []).map((row) => {
    const refs: Record<string, unknown> = {};
    if (isRecord(row.relationships)) {
      for (const [field, rel] of Object.entries(row.relationships)) {
        if (isRecord(rel) && isRecord(rel.data)) {
          refs[field] = rel.data.id;
        }
      }
    }
    return { ...refs, ...(isRecord(row.attributes) ? row.attributes : {}) };
  });
}

async function createProfileThroughApi(request: APIRequestContext, name: string): Promise<string> {
  const reply = await api(request, 'POST', '/api/profiles', { data: { type: 'profiles', attributes: { name } } });
  expect(reply.status, reply.text).toBe(201);
  return String((reply.body.data as { id: string }).id);
}

async function deleteProfile(request: APIRequestContext, id: string): Promise<void> {
  await api(request, 'DELETE', `/api/profiles/${id}`);
}

/** `/profiles/:id`: the profile editor (`core.profile-editor`). */
class ProfileEditor {
  constructor(private readonly page: Page) {}

  async goto(id: string): Promise<void> {
    await this.page.goto(tenantPath(`/profiles/${id}`));
    await waitForContentReady(this.page, this.page.getByRole('heading', { level: 1 }));
  }

  tab(name: 'System permissions' | 'Object permissions' | 'Field permissions') {
    return this.page.getByRole('tab', { name });
  }

  /** Saves, then waits for the editor to re-read its rows: the API shows a grant before the tab
   * does, and an edit made on the old rows writes nothing. */
  async save(): Promise<void> {
    const save = this.page.getByRole('tabpanel').getByRole('button', { name: 'Save' });
    await save.click();
    await expect(save).not.toHaveAttribute('aria-busy', 'true', { timeout: 30_000 });
    await expect(save).toBeDisabled();
  }
}

test.describe('Profiles', forSlice('p2/04'), () => {
  requireSlices();

  test('an admin creates a profile and grants it a system permission', async ({ page, request }) => {
    // R16: the list, New, then the editor's System permissions tab: catalog labels, by category
    const name = randomName('Acc profile');
    await page.goto(tenantPath('/profiles'));
    await page.getByRole('link', { name: /new/i }).or(page.getByRole('button', { name: /new/i })).first().click();
    // the generic record form (kn.record-form) labels a field by its name
    await page.getByRole('textbox', { name: /^name\b/i }).fill(name);
    await page.getByRole('button', { name: /save|create/i }).click();
    const id = await profileIdOf(request, name);

    const editor = new ProfileEditor(page);
    await editor.goto(id);
    await expect(page.getByRole('heading', { level: 1 })).toHaveText(name);
    await editor.tab('System permissions').click();
    await expect(page.getByRole('heading', { name: 'Data & Reporting' })).toBeVisible();
    await page.getByRole('checkbox', { name: 'API Access' }).check();
    await page.getByRole('checkbox', { name: 'Manage List Views' }).check();
    await editor.save();

    await expect
      .poll(async () => (await grantsOf(request, 'profile-system-permissions', id)).map((g) => g.permissionName).sort())
      .toEqual(['API_ACCESS', 'MANAGE_LISTVIEWS']);
    await page.reload();
    await editor.tab('System permissions').click();
    await expect(page.getByRole('checkbox', { name: 'API Access' })).toBeChecked();
    await expect(page.getByRole('checkbox', { name: 'View All Data' })).not.toBeChecked();
    await deleteProfile(request, id);
  });

  test("an admin sets a profile's object permissions", async ({ page, request, data }) => {
    // R16: four checkboxes per collection; clearing every flag deletes the grant
    const collection = await data.defineCollection({ fields: [{ name: 'title', type: 'STRING' }] }, {deferRecordRouteUntilAuthorized: true});
    const id = await createProfileThroughApi(request, randomName('Acc profile'));
    const editor = new ProfileEditor(page);
    await editor.goto(id);
    await editor.tab('Object permissions').click();
    await page.getByRole('checkbox', { name: `${collection.displayName}: Read` }).check();
    await page.getByRole('checkbox', { name: `${collection.displayName}: Create` }).check();
    await editor.save();
    await expect
      .poll(async () => (await grantsOf(request, 'profile-object-permissions', id)).map((g) => [g.canRead, g.canCreate, g.canEdit, g.canDelete]))
      .toEqual([[true, true, false, false]]);

    await page.getByRole('checkbox', { name: `${collection.displayName}: Read` }).uncheck();
    await page.getByRole('checkbox', { name: `${collection.displayName}: Create` }).uncheck();
    await editor.save();
    await expect.poll(async () => (await grantsOf(request, 'profile-object-permissions', id)).length).toBe(0);
    await deleteProfile(request, id);
  });

  test('an admin hides a field for a profile', async ({ page, request, data }) => {
    // R16: a visibility select per field; Visible deletes the grant
    const collection = await data.defineCollection({
      fields: [
        { name: 'title', type: 'STRING' },
        { name: 'secret', displayName: 'Secret', type: 'STRING' },
      ],
    }, {deferRecordRouteUntilAuthorized: true});
    const id = await createProfileThroughApi(request, randomName('Acc profile'));
    const editor = new ProfileEditor(page);
    await editor.goto(id);
    await editor.tab('Field permissions').click();
    await page.getByLabel('Collection').selectOption({ label: collection.displayName });
    await page.getByLabel('Secret visibility').selectOption({ label: 'Hidden' });
    await editor.save();
    await expect
      .poll(async () => (await grantsOf(request, 'profile-field-permissions', id)).map((g) => g.visibility))
      .toEqual(['HIDDEN']);

    await page.getByLabel('Secret visibility').selectOption({ label: 'Visible' });
    await editor.save();
    await expect.poll(async () => (await grantsOf(request, 'profile-field-permissions', id)).length).toBe(0);
    await deleteProfile(request, id);
  });

  test('a built-in profile is read-only except its object and field permissions', async ({ page, request, data }) => {
    // R13, C5: no Edit or Delete, system permissions disabled; object grants still save
    const collection = await data.defineCollection({}, {deferRecordRouteUntilAuthorized: true});
    const id = await profileIdOf(request, 'Standard User');
    const editor = new ProfileEditor(page);
    await editor.goto(id);
    await expect(page.getByText('Built in', { exact: true })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Edit' })).toHaveCount(0);
    await expect(page.getByRole('button', { name: 'Delete' })).toHaveCount(0);
    await expect(page.getByRole('button', { name: 'Copy' })).toBeVisible();
    await editor.tab('System permissions').click();
    await expect(page.getByRole('checkbox', { name: 'API Access' })).toBeChecked();
    await expect(page.getByRole('checkbox', { name: 'API Access' })).toBeDisabled();

    await editor.tab('Object permissions').click();
    await page.getByRole('checkbox', { name: `${collection.displayName}: Read` }).check();
    await editor.save();
    await expect
      .poll(async () =>
        (await grantsOf(request, 'profile-object-permissions', id)).filter((g) => g.collectionId === collection.id).length,
      )
      .toBe(1);
  });

  test('an admin copies a profile', async ({ page, request }) => {
    // C6: Copy creates a custom profile with the source's grants as its own rows
    const source = await profileIdOf(request, 'Contract Manager');
    const name = randomName('Acc copy');
    const editor = new ProfileEditor(page);
    await editor.goto(source);
    await page.getByRole('button', { name: 'Copy' }).click();
    const dialog = page.getByRole('dialog');
    await expect(dialog.getByLabel('Name')).toHaveValue('Copy of Contract Manager');
    await dialog.getByLabel('Name').fill(name);
    await dialog.getByRole('button', { name: /copy|create|save/i }).click();
    await expect(page.getByRole('heading', { level: 1 })).toHaveText(name);

    const copy = await profileIdOf(request, name);
    const sourceGrants = (await grantsOf(request, 'profile-system-permissions', source)).map((g) => g.permissionName).sort();
    await expect
      .poll(async () => (await grantsOf(request, 'profile-system-permissions', copy)).map((g) => g.permissionName).sort())
      .toEqual(sourceGrants);
    await expect(page.getByText('Built in', { exact: true })).toHaveCount(0);
    await deleteProfile(request, copy);
  });

  test('the collection wizard grants the chosen profiles access', async ({ page, request, data }) => {
    // R15: Basics, Fields, Authorization, Review; one object grant per profile with a flag set
    const name = `acc_p204_wizard_${Date.now().toString(36)}`;
    const wizard = new CollectionWizardPage(page);
    await wizard.goto();
    await wizard.fillBasics({ displayName: `Wizard ${name}`, name });
    await wizard.nextButton.click();
    await wizard.addField({ name: 'title', displayName: 'Title', type: 'STRING' });
    await wizard.nextButton.click();
    await expect(wizard.authorizationStep).toBeVisible();
    await expect.poll(() => wizard.currentStep()).toBe(3);
    await page.getByRole('checkbox', { name: 'Standard User: Read' }).check();
    await page.getByRole('checkbox', { name: 'Standard User: Create' }).check();
    await wizard.nextButton.click();
    await expect(wizard.reviewName).toHaveText(name);
    await expect(page.getByTestId('wizard-review-grants')).toContainText('Standard User');

    await wizard.createButton.click();
    await data.track(name);
    await expect(page.getByTestId('collection-detail-page')).toBeVisible();
    const standard = await profileIdOf(request, 'Standard User');
    const created = await api(request, 'GET', `/api/collections?filter[name][eq]=${name}`);
    const collectionId = String((created.body.data as { id: string }[])[0].id);
    await expect
      .poll(async () =>
        (await grantsOf(request, 'profile-object-permissions', standard))
          .filter((g) => g.collectionId === collectionId)
          .map((g) => [g.canRead, g.canCreate, g.canEdit, g.canDelete]),
      )
      .toEqual([[true, true, false, false]]);
  });
});
