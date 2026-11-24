/** P2/19 browser jobs. Controlled read-response faults test UI rendering only, never backend quota proof. */
import { randomUUID } from 'node:crypto';
import { api, expect, isRecord, requireSlices, tenantPath, test } from '../../support/ui';
import { forSlice } from '../../support/slices';

/** A plain config type for the concurrent-edit case. */
const TYPE = 'global-picklists';
const isAudit = (url: string) => new URL(url).pathname.endsWith('/api/admin/config/audit');

test.describe('P2.19 generated administration workflows', forSlice('p2/19'), () => {
  requireSlices();

  test('a stale save is refused, the draft is kept, and the audit pages by position', async ({ page, request }) => {
    const name = `acc-editor-${randomUUID()}`;
    // A type whose writes leave authorization alone: a profile write changes authz, which closes
    // every open view (spec p2/29 annex §5), so no draft outlives it (spec p2/19 §10 → Open).
    const made = await api(request, 'POST', `/api/${TYPE}`, {
      data: { type: TYPE, attributes: { name, description: 'baseline', restricted: false, values: [{ value: 'a', label: 'A' }] } },
    });
    expect(made.status).toBe(201);
    const id = isRecord(made.body.data) ? String(made.body.data.id) : '';
    const second = await page.context().newPage();
    try {
      await page.goto(tenantPath(`/config/${TYPE}/${id}`));
      await second.goto(tenantPath(`/config/${TYPE}/${id}`));
      const first = page.getByTestId('config-form');
      const other = second.getByTestId('config-form');
      // Both forms hold the loaded record before either draft starts.
      for (const p of [page, second]) {
        await expect(p.getByTestId('config-history').getByTestId('config-version')).toHaveCount(1);
        await expect(p.getByTestId('config-form').getByRole('textbox', { name: /^description\b/i })).toHaveValue('baseline');
      }
      await first.getByRole('textbox', { name: /^description\b/i }).fill('winner');
      await other.getByRole('textbox', { name: /^description\b/i }).fill('retained loser');
      const saved = page.waitForResponse((r) => r.request().method() === 'PATCH' && r.url().includes(`/api/${TYPE}/${id}`));
      await first.getByRole('button', { name: /^save$/i }).click();
      expect((await saved).status()).toBe(200);
      const refused = second.waitForResponse((r) => r.request().method() === 'PATCH' && r.url().includes(`/api/${TYPE}/${id}`));
      await other.getByRole('button', { name: /^save$/i }).click();
      expect((await refused).status()).toBe(409);
      await expect(second.getByTestId('record-conflict-dialog')).toBeVisible();
      // The conflict dialog is modal, so the form behind it is hidden from the accessibility tree.
      await expect(other.getByRole('textbox', { name: /^description\b/i, includeHidden: true })).toHaveValue('retained loser');
      const current = await api(request, 'GET', `/api/${TYPE}/${id}`);
      const attrs = isRecord(current.body.data) && isRecord(current.body.data.attributes) ? current.body.data.attributes : {};
      expect(attrs.description).toBe('winner');

      await page.goto(tenantPath('/setup-audit'));
      const audit = page.getByTestId('config-audit');
      // The seeded setup-audit view labels its type filter "Configuration type" (#783).
      await audit.getByLabel(/^(configuration )?type$/i).selectOption(TYPE);
      await audit.getByLabel(/^item id$/i).fill(id);
      await audit.getByLabel(/^per page$/i).selectOption('1');
      const filtered = page.waitForResponse((r) => isAudit(r.url()) && new URL(r.url()).searchParams.get('filter[recordUUID][eq]') === id);
      await audit.getByRole('button', { name: /^apply$/i }).click();
      expect((await filtered).status()).toBe(200);
      await expect(audit.getByTestId('config-audit-entry')).toHaveCount(1);
      const next = page.waitForResponse((r) => isAudit(r.url()) && new URL(r.url()).searchParams.has('filter[before]'));
      await audit.getByRole('button', { name: /^next page$/i }).click();
      expect((await next).status()).toBe(200);
      const refreshed = page.waitForResponse((r) => isAudit(r.url()) && !new URL(r.url()).searchParams.has('filter[before]'));
      await audit.getByRole('button', { name: /^refresh$/i }).click();
      const fresh = await refreshed;
      expect(fresh.status()).toBe(200);
      const body: unknown = await fresh.json();
      const firstId = isRecord(body) && Array.isArray(body.data) && isRecord(body.data[0]) ? String(body.data[0].id) : '';
      expect(firstId.startsWith(`${TYPE}/${id}/`)).toBe(true);
      await expect(audit.getByTestId('config-audit-entry')).toHaveCount(1);
      await expect(audit.getByTestId('config-audit-entry')).toHaveAttribute('data-entry-id', firstId);
    } finally {
      await second.close();
      expect((await api(request, 'DELETE', `/api/${TYPE}/${id}`)).status).toBe(204);
    }
  });

  test('history compares with the current version and a revert adds a version', async ({ page, request }) => {
    const name = `acc-history-${randomUUID()}`;
    const made = await api(request, 'POST', '/api/profiles', {
      data: { type: 'profiles', attributes: { name, description: 'first' } },
    });
    expect(made.status).toBe(201);
    const id = isRecord(made.body.data) ? String(made.body.data.id) : '';
    try {
      const changed = await api(request, 'PATCH', `/api/profiles/${id}`, {
        data: { type: 'profiles', id, attributes: { description: 'second' } },
      });
      expect(changed.status).toBe(200);
      await page.goto(tenantPath(`/config/profiles/${id}`));
      const history = page.getByTestId('config-history');
      await expect(history.getByTestId('config-version')).toHaveCount(2);
      const oldest = history.locator('[data-testid="config-version"][data-version="1"]');
      await oldest.getByRole('button', { name: /compare/i }).click();
      await expect(history.getByTestId('config-diff')).toContainText('description');
      await oldest.getByRole('button', { name: /^revert$/i }).click();
      const reverted = page.waitForResponse((r) => r.request().method() === 'POST' && r.url().includes('/_revert'));
      await page.getByRole('alertdialog').getByRole('button', { name: /^revert$/i }).click();
      expect((await reverted).status()).toBe(201);
      await expect(history.getByTestId('config-version')).toHaveCount(3);
      const now = await api(request, 'GET', `/api/profiles/${id}`);
      const attrs = isRecord(now.body.data) && isRecord(now.body.data.attributes) ? now.body.data.attributes : {};
      expect(attrs.description).toBe('first');
    } finally {
      expect((await api(request, 'DELETE', `/api/profiles/${id}`)).status).toBe(204);
    }
  });

  test('settings show the effective source apart from this tenant override', async ({ page, request }) => {
    const real = await api(request, 'GET', '/api/admin/settings');
    expect(real.status).toBe(200);
    const rows = (Array.isArray(real.body.data) ? real.body.data.filter(isRecord) : []).filter((item) => {
      const attrs = isRecord(item.attributes) ? item.attributes : {};
      return !(isRecord(attrs.definition) && isRecord(attrs.definition.quota));
    });
    expect(rows.length).toBeGreaterThan(0);
    await page.goto(tenantPath('/settings'));
    for (const item of rows.slice(0, 10)) {
      const attrs = isRecord(item.attributes) ? item.attributes : {};
      const row = page.locator(`[data-testid="setting-row"][data-key="${String(attrs.key)}"]`);
      await expect(row).toBeVisible();
      const source = isRecord(attrs.source) ? attrs.source : {};
      expect(typeof source.scope).toBe('string');
      await expect(row.getByTestId('setting-effective-source')).toHaveText(String(source.scope));
      const definition = isRecord(attrs.definition) ? attrs.definition : {};
      const scopes = Array.isArray(definition.allowedScopes) ? definition.allowedScopes : [];
      if (!scopes.includes('tenant') || definition.protected === true) {
        await expect(row.getByRole('button', { name: /^edit$/i })).toHaveCount(0);
      }
    }
  });

  test('quota finite, zero, unlimited, exceeded and unknown states stay distinct', async ({ page }) => {
    const states = [
      { value: 10, used: 2, state: 'within' },
      { value: 0, used: 0, state: 'at' },
      { value: null, used: 3, state: 'unlimited' },
      { value: 1, used: 2, state: 'over' },
      { value: 10, used: null, state: 'unknown' },
    ];
    for (const state of states) {
      await page.route('**/api/admin/settings*', async (route) => {
        const response = await route.fetch();
        const body: unknown = await response.json();
        if (!isRecord(body) || !Array.isArray(body.data)) throw new Error('actual settings fixture missing');
        const quota = body.data.find(
          (d) => isRecord(d) && isRecord(d.attributes) && isRecord(d.attributes.definition) && isRecord(d.attributes.definition.quota),
        );
        if (!isRecord(quota) || !isRecord(quota.attributes)) throw new Error('P2/19 requires a registered quota definition');
        quota.attributes.value = state.value;
        quota.meta = state.used === null ? {} : { usage: { counter: 'count', used: state.used } };
        body.data = [quota];
        await route.fulfill({ response, body: JSON.stringify(body) });
      });
      await page.goto(tenantPath('/quotas'));
      const row = page.getByTestId('quota-row');
      await expect(row).toHaveCount(1);
      await expect(row).toHaveAttribute('data-state', state.state);
      if (state.used === null) await expect(row.getByTestId('quota-used')).not.toHaveText('0');
      if (state.value === null || state.used === null) await expect(row.getByTestId('quota-state')).not.toContainText('%');
      await page.unroute('**/api/admin/settings*');
    }
  });

  test('the data dictionary reads real graph dependencies and survives reload', async ({ page }) => {
    await page.goto(tenantPath('/config-dictionary'));
    const dictionary = page.getByTestId('config-dictionary');
    await expect(dictionary).toBeVisible();
    await expect(dictionary.locator('[data-testid="config-type-row"][data-type="profiles"]')).toBeVisible();
    await dictionary.getByLabel(/^type$/i).selectOption('profiles');
    const item = dictionary.getByLabel(/^item$/i);
    await expect(item).toBeEnabled();
    const first = await item.locator('option').nth(1).getAttribute('value');
    expect(first).toBeTruthy();
    await item.selectOption(first ?? '');
    await expect(dictionary.getByTestId('config-dependencies')).toBeVisible();
    await expect(dictionary.getByTestId('config-dependants')).toBeVisible();
    await page.reload();
    await expect(page.getByTestId('config-dictionary')).toBeVisible();
    await expect(page.getByTestId('error-message')).toHaveCount(0);
  });

  test('a tenant admin who is not a platform admin sees the refusal, never another tenant', async ({ page, request }) => {
    // The UI fixture admin holds no MANAGE_TENANTS: core refuses the list, and the shell offers no
    // tenants route, so no tenant row and no tenant control ever renders.
    let mutations = 0;
    await page.route('**/api/admin/tenants**', async (route) => {
      if (['POST', 'PATCH', 'DELETE'].includes(route.request().method())) mutations++;
      await route.continue();
    });
    expect((await api(request, 'GET', '/api/admin/tenants')).status).toBe(403);
    await page.goto(tenantPath('/tenants'));
    await expect(page.getByTestId('not-found-page')).toBeVisible();
    await expect(page.getByTestId('tenants')).toHaveCount(0);
    await expect(page.getByTestId('tenant-row')).toHaveCount(0);
    expect(mutations).toBe(0);
  });
});
