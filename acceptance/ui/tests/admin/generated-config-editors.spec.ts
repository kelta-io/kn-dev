/** P2/19 generated config editors: one view, `core.config-editor`, serves every config type. */
import { randomUUID } from 'node:crypto';
import { api, expect, isRecord, requireSlices, tenantPath, test } from '../../support/ui';
import { forSlice } from '../../support/slices';

const PROFILES_LIST = /\/api\/profiles(\?.*)?$/;

test.describe('P2.19 generated config editors', forSlice('p2/19'), () => {
  requireSlices();

  test('every discovered config type has a working generated editor deep link', async ({ page, request }) => {
    const response = await api(request, 'GET', '/api/admin/config/types');
    expect(response.status).toBe(200);
    const types = Array.isArray(response.body.data) ? response.body.data.filter(isRecord) : [];
    expect(types.length).toBeGreaterThan(0);
    // Each editor opens in about 2 s; Phase 3's config types took the walk past the suite's 60 s
    // test budget (gate 42942791189: 30 types in 62 s). The budget grows with the catalog.
    test.setTimeout(30_000 + types.length * 5_000);
    for (const type of types) {
      const attrs = isRecord(type.attributes) ? type.attributes : {};
      expect(typeof attrs.name).toBe('string');
      await page.goto(tenantPath(`/config/${encodeURIComponent(String(attrs.name))}`));
      const editor = page.getByTestId('config-editor');
      await expect(editor).toBeVisible();
      await expect(editor).toHaveAttribute('data-config-type', String(attrs.name));
      await expect(editor.getByTestId('config-list')).toBeVisible();
      await expect(editor.getByRole('heading', { level: 1 })).toHaveText(String(attrs.displayName ?? attrs.name));
      await expect(editor.getByTestId('error-message')).toHaveCount(0);
      if (attrs.readOnly === true) {
        await expect(editor.getByRole('link', { name: /^new$/i })).toHaveCount(0);
        await expect(editor.getByRole('button', { name: /^(edit|delete)$/i })).toHaveCount(0);
      }
    }
  });

  test('a failed item request is an error rather than a successful empty list', async ({ page }) => {
    await page.route(PROFILES_LIST, (route) =>
      route.request().method() === 'GET'
        ? route.fulfill({
            status: 503,
            contentType: 'application/vnd.api+json',
            body: JSON.stringify({ errors: [{ status: '503', code: 'UNAVAILABLE', title: 'Unavailable' }] }),
          })
        : route.continue(),
    );
    await page.goto(tenantPath('/config/profiles'));
    const editor = page.getByTestId('config-editor');
    await expect(editor.getByTestId('error-message')).toBeVisible();
    await expect(editor.getByTestId('empty-state')).toHaveCount(0);
  });

  test('a generated form validates a required value and creates through the common pipeline', async ({
    page,
    request,
  }) => {
    const name = `acc-p219-${randomUUID()}`;
    let id: string | undefined;
    try {
      await page.goto(tenantPath('/config/profiles/new'));
      const editor = page.getByTestId('config-editor');
      const form = editor.getByTestId('config-form');
      const input = form.getByRole('textbox', { name: /^name\b/i });
      await input.fill('');
      await form.getByRole('button', { name: /^save$/i }).click();
      await expect(input).toHaveAttribute('aria-invalid', 'true');
      await input.fill(name);
      await form.getByRole('button', { name: /^save$/i }).click();
      await expect(page).toHaveURL(/\/config\/profiles\/prf_[0-9A-Za-z]{22}$/);
      id = page.url().split('/').pop();
      await expect(page.getByTestId('config-history').getByTestId('config-version')).toHaveCount(1);
      const stored = await api(request, 'GET', `/api/profiles/${id}`);
      expect(stored.status).toBe(200);
      await page.reload();
      await expect(page.getByTestId('config-form').getByRole('textbox', { name: /^name\b/i })).toHaveValue(name);
    } finally {
      // Recover by our unique name even when a UI assertion failed after the create committed.
      if (!id) {
        const stored = await api(request, 'GET', `/api/profiles?filter[name][eq]=${encodeURIComponent(name)}`);
        const rows = Array.isArray(stored.body.data) ? stored.body.data.filter(isRecord) : [];
        if (rows[0]) id = String(rows[0].id);
      }
      if (id) expect((await api(request, 'DELETE', `/api/profiles/${id}`)).status).toBe(204);
    }
  });
});
