/**
 * P8.43 — the generated Setup forms (spec specs/p8/43-setup-repair.md R1–R8, R24–R26): choices,
 * references by key, structured values and a job's parameters are drawn from the type's schema, so
 * nothing here types JSON or a stored word. Passed on a local stack, 2027-01-01.
 */
import { randomUUID } from 'node:crypto';
import type { APIRequestContext, Locator, Page } from '@playwright/test';
import { CollectionDetailPage } from '../../support/pages';
import { forSlice } from '../../support/slices';
import { api, expect, isRecord, requireSlices, tenantPath, test } from '../../support/ui';

const form = (page: Page): Locator => page.getByTestId('config-form');

/** The new-item form at `path`, once its fields are drawn. */
async function openForm(page: Page, path: string): Promise<Locator> {
  await page.goto(tenantPath(path));
  await expect(form(page).getByRole('button', { name: /^save$/i })).toBeVisible();
  return form(page);
}

/** The values a native select offers, without the empty choice. */
const valuesOf = (select: Locator): Promise<string[]> =>
  select
    .locator('option')
    .evaluateAll((options) => options.map((option) => (option as HTMLOptionElement).value).filter((value) => value !== ''));

const attributesOf = (body: Record<string, unknown>): Record<string, unknown> =>
  isRecord(body.data) && isRecord(body.data.attributes) ? body.data.attributes : {};

/** The served JSON Schema properties of a config type or a collection. */
async function propertiesOf(request: APIRequestContext, name: string): Promise<Record<string, unknown>> {
  const type = await api(request, 'GET', `/api/admin/config/types/${name}`);
  expect(type.status, type.text.slice(0, 300)).toBe(200);
  const schema = attributesOf(type.body).schema;
  return isRecord(schema) && isRecord(schema.properties) ? schema.properties : {};
}

async function removeByName(request: APIRequestContext, type: string, name: string): Promise<void> {
  const found = await api(request, 'GET', `/api/${type}?filter[name][eq]=${encodeURIComponent(name)}`);
  const rows = Array.isArray(found.body.data) ? found.body.data.filter(isRecord) : [];
  for (const row of rows) expect((await api(request, 'DELETE', `/api/${type}/${String(row.id)}`)).status).toBe(204);
}

test.describe('P8.43 generated Setup forms', forSlice('p8/43'), () => {
  requireSlices();

  test('a choice is a select with the served values', async ({ page, request }) => {
    for (const [path, type, label, field] of [
      ['/connected-apps/new', 'connected-apps', /^Client type/, 'clientType'],
      ['/approvals/new', 'approval-processes', /^Record editability/, 'recordEditability'],
      ['/oidc-providers/new', 'oidc-providers', /^Link rule/, 'linkRule'],
    ] as const) {
      const property = (await propertiesOf(request, type))[field];
      const served = isRecord(property) && Array.isArray(property.enum) ? property.enum : [];
      expect(served.length, `${type}.${field} has choices`).toBeGreaterThan(1);
      const opened = await openForm(page, path);
      expect(await valuesOf(opened.getByRole('combobox', { name: label }))).toEqual(served);
    }
  });

  test('a reference by key is picked by name and stored by key', async ({ page, request, data }) => {
    const collection = await data.defineCollection(
      { fields: [{ name: 'title', displayName: 'Title', type: 'STRING' }] },
      { deferRecordRouteUntilAuthorized: true },
    );
    // A tenant's own rows start with `tenant.`.
    const name = `tenant.acc-p843-${randomUUID().slice(0, 8)}`;
    try {
      const opened = await openForm(page, '/config/ui-record-actions/new');
      await opened.getByRole('textbox', { name: /^Name\b/ }).fill(name);
      const picker = opened.getByRole('combobox', { name: /^Collection/ });
      await picker.fill(collection.displayName);
      await page.getByRole('option', { name: collection.displayName }).click();
      await expect(picker).toHaveValue(new RegExp(collection.displayName));
      await opened.getByRole('textbox', { name: /^Label/ }).fill('Go home');
      await opened.getByRole('combobox', { name: /^Kind/ }).selectOption('route');
      await opened.getByRole('textbox', { name: /^Route/ }).fill('core.app.home');
      await opened.getByRole('button', { name: /^save$/i }).click();
      await expect(page).not.toHaveURL(/\/new$/);
      const stored = await api(request, 'GET', `/api/ui-record-actions?filter[name][eq]=${name}`);
      const row = Array.isArray(stored.body.data) ? stored.body.data.find(isRecord) : undefined;
      expect(isRecord(row?.attributes) ? row.attributes.collection : undefined).toBe(collection.name);
    } finally {
      await removeByName(request, 'ui-record-actions', name);
    }
  });

  test('a connected app is created with no JSON typed', async ({ page, request }) => {
    const name = `acc-p843-${randomUUID().slice(0, 8)}`;
    try {
      const opened = await openForm(page, '/connected-apps/new');
      await opened.getByRole('textbox', { name: /^Name\b/ }).fill(name);
      await opened.getByRole('combobox', { name: /^Client type/ }).selectOption('public');
      // A unique list of enum values is a set of checkboxes (R3).
      const grants = opened.getByRole('group', { name: /^Grant types/ });
      await grants.getByRole('checkbox', { name: 'authorization_code' }).check();
      await grants.getByRole('checkbox', { name: 'refresh_token' }).check();
      const scopes = opened.getByRole('group', { name: /^Scopes/ });
      await scopes.getByRole('checkbox', { name: 'openid' }).check();
      await scopes.getByRole('checkbox', { name: 'api' }).check();
      const uris = opened.getByRole('group', { name: /^Redirect URIs/ });
      await uris.getByRole('button', { name: /^Add/ }).click();
      await uris.getByRole('textbox').fill('https://app.example.invalid/callback');
      await opened.getByRole('button', { name: /^save$/i }).click();
      await expect(page).not.toHaveURL(/\/new$/);

      const stored = await api(request, 'GET', `/api/connected-apps?filter[name][eq]=${name}`);
      const row = Array.isArray(stored.body.data) ? stored.body.data.find(isRecord) : undefined;
      const attributes = isRecord(row?.attributes) ? row.attributes : {};
      expect(attributes.clientType).toBe('public');
      expect([...(attributes.grantTypes as string[])].sort()).toEqual(['authorization_code', 'refresh_token']);
      expect([...(attributes.scopes as string[])].sort()).toEqual(['api', 'openid']);
      expect(attributes.redirectUris).toEqual(['https://app.example.invalid/callback']);
    } finally {
      await removeByName(request, 'connected-apps', name);
    }
  });

  test("a job's parameters follow its type", async ({ page }) => {
    const opened = await openForm(page, '/scheduled-jobs/new');
    const parameters = opened.getByRole('group', { name: /^Parameters/ });
    await expect(opened.getByText(/job type first/i)).toBeVisible();
    const type = opened.getByRole('combobox', { name: /^Job type/ });
    const choose = async (label: string) => {
      await type.fill(label);
      await page.getByRole('option', { name: label }).first().click();
    };
    await choose('Run a flow');
    await expect(parameters.getByRole('combobox', { name: /^Flow/ })).toBeVisible();
    // A type whose schema has no members has nothing to set.
    await choose('Job run retention');
    await expect(parameters.getByRole('combobox', { name: /^Flow/ })).toHaveCount(0);
    await expect(opened.getByText('Nothing to set')).toBeVisible();
  });

  test('saving an untouched structured value leaves it as stored', async ({ page, request }) => {
    const name = `acc-p843-${randomUUID().slice(0, 8)}`;
    const created = await api(request, 'POST', '/api/connected-apps', {
      data: {
        type: 'connected-apps',
        attributes: {
          name,
          clientType: 'public',
          grantTypes: ['refresh_token', 'authorization_code'],
          scopes: ['openid', 'api'],
          redirectUris: ['https://b.example.invalid/cb', 'https://a.example.invalid/cb'],
        },
      },
    });
    expect(created.status, created.text.slice(0, 300)).toBe(201);
    const id = isRecord(created.body.data) ? String(created.body.data.id) : '';
    try {
      const before = attributesOf((await api(request, 'GET', `/api/connected-apps/${id}`)).body);
      const opened = await openForm(page, `/connected-apps/${id}`);
      const sent = page.waitForRequest((req) => req.method() === 'PATCH' && req.url().endsWith(`/api/connected-apps/${id}`));
      await opened.getByRole('spinbutton', { name: /^Access token/ }).fill('600');
      await opened.getByRole('button', { name: /^save$/i }).click();
      const body = (await sent).postDataJSON() as Record<string, unknown>;
      expect(Object.keys(attributesOf(body))).toEqual(['accessTokenTtlSeconds']);
      await expect
        .poll(async () => attributesOf((await api(request, 'GET', `/api/connected-apps/${id}`)).body).accessTokenTtlSeconds)
        .toBe(600);
      const after = attributesOf((await api(request, 'GET', `/api/connected-apps/${id}`)).body);
      for (const field of ['grantTypes', 'scopes', 'redirectUris', 'permissions']) {
        expect(after[field], field).toEqual(before[field]);
      }
    } finally {
      await removeByName(request, 'connected-apps', name);
    }
  });

  test('the served schemas list the choices patterns hid', async ({ request }) => {
    const enumOf = (properties: Record<string, unknown>, field: string): unknown => {
      const property = properties[field];
      return isRecord(property) ? property.enum : undefined;
    };
    const jobs = await propertiesOf(request, 'scheduled-jobs');
    expect(enumOf(jobs, 'overlap')).toEqual(['skip', 'allow']);
    expect(enumOf(jobs, 'missedRuns')).toEqual(['once', 'skip']);
    expect(enumOf(jobs, 'onNonWorkingDay')).toEqual(['run', 'skip', 'next', 'previous']);
    const tables = await propertiesOf(request, 'decision-tables');
    expect(enumOf(tables, 'hitPolicy')).toEqual(['first', 'unique', 'collect']);
    expect(enumOf(tables, 'noMatch')).toEqual(['empty', 'error']);
    const protocol = (await propertiesOf(request, 'llm-models')).protocol;
    expect(isRecord(protocol) ? protocol['x-kn-ref'] : undefined).toMatchObject({ type: 'llm-protocols', by: 'key' });

    const refused = await api(request, 'POST', '/api/scheduled-jobs', {
      data: {
        type: 'scheduled-jobs',
        attributes: {
          name: `acc-p843-${randomUUID().slice(0, 8)}`,
          jobType: 'core.job-runs.retention',
          cron: '0 3 * * *',
          overlap: 'sometimes',
        },
      },
    });
    expect(refused.status).toBe(400);
    const errors = Array.isArray(refused.body.errors) ? refused.body.errors : [];
    expect(errors).toContainEqual(
      expect.objectContaining({ code: 'enum', source: { pointer: '/data/attributes/overlap' } }),
    );
  });

  test('a create form is headed in the singular', async ({ page }) => {
    for (const [path, heading] of [
      ['/lifecycles/new', 'New lifecycle'],
      ['/connectors/new', 'New connector'],
      ['/approvals/new', 'New approval process'],
    ] as const) {
      const opened = await openForm(page, path);
      await expect(opened.getByRole('heading', { level: 1 })).toHaveText(heading);
    }
    const opened = await openForm(page, '/config/message-templates/new');
    await expect(opened.getByRole('heading', { level: 1 })).toHaveText('New item in Message templates');
  });
});

test.describe('P8.43 the field panel', forSlice('p8/43'), () => {
  requireSlices('07');

  test("a field's API name follows its display name until it is typed", async ({ page, data }) => {
    const collection = await data.defineCollection({}, { deferRecordRouteUntilAuthorized: true });
    const detail = new CollectionDetailPage(page);
    await detail.goto(collection.id);
    await detail.addFieldButton.click();
    const panel = page.getByTestId('field-dialog');
    const name = panel.getByLabel('Name', { exact: true });
    const displayName = panel.getByLabel('Display name');
    await expect(panel.getByRole('textbox').first()).toHaveAttribute('data-testid', 'field-dialog-display-name');
    await displayName.fill('Due date');
    await expect(name).toHaveValue('due_date');
    await name.fill('deadline');
    await displayName.fill('Final due date');
    await expect(name).toHaveValue('deadline');
  });

  test('a refused field takes focus, and an optional formula is not marked required', async ({ page, data }) => {
    const collection = await data.defineCollection({}, { deferRecordRouteUntilAuthorized: true });
    const detail = new CollectionDetailPage(page);
    await detail.goto(collection.id);
    await detail.addFieldButton.click();
    const panel = page.getByTestId('field-dialog');
    await panel.getByLabel('Type', { exact: true }).selectOption('STRING');
    await expect(panel.getByText('Applies when')).toBeVisible();
    await expect(panel.getByText(/\(required\)/)).toHaveCount(0);
    await panel.getByRole('button', { name: 'Add field' }).click();
    const displayName = panel.getByLabel('Display name');
    await expect(displayName).toHaveAttribute('aria-invalid', 'true');
    await expect(displayName).toBeFocused();
    await expect(displayName).toBeInViewport();
  });
});
