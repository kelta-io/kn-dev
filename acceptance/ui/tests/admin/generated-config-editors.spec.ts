/** Draft P2/19 browser contracts; not deployed proof or implementation approval. */
import { randomUUID } from 'node:crypto';
import { api, expect, isRecord, requireSlices, tenantPath, test } from '../../support/ui';
import { forSlice } from '../../support/slices';

test.describe('P2.19 generated config editors', forSlice('p2/19'), () => {
  requireSlices();

  test('every discovered config type has a working generated editor deep link', async ({ page, request }) => {
    const response = await api(request, 'GET', '/api/admin/config/types');
    expect(response.status).toBe(200);
    expect(Array.isArray(response.body.data)).toBe(true);
    const types = Array.isArray(response.body.data) ? response.body.data.filter(isRecord) : [];
    expect(types.length).toBeGreaterThan(0);
    for (const type of types) {
      expect(isRecord(type.attributes)).toBe(true);
      const attrs = isRecord(type.attributes) ? type.attributes : {};
      expect(typeof attrs.name).toBe('string');
      await page.goto(tenantPath(`/config/${encodeURIComponent(String(attrs.name))}`));
      const editor = page.getByTestId('config-editor');
      await expect(editor).toBeVisible();
      await expect(editor.getByRole('heading', { level: 1 })).toHaveText(String(attrs.displayName));
      await expect(editor.getByTestId('config-list')).toBeVisible();
      await expect(editor.getByTestId('error-message')).toHaveCount(0);
      if (attrs.readOnly === true) {
        await expect(editor.getByRole('button', { name: /^new$/i })).toHaveCount(0);
        await expect(editor.getByRole('button', { name: /^(edit|delete)$/i })).toHaveCount(0);
      }
    }
  });

  test('a failed item request is an error rather than a successful empty list', async ({ page }) => {
    await page.route('**/api/admin/config/types/profiles/records*', route => route.fulfill({
      status: 503,
      contentType: 'application/vnd.api+json',
      body: JSON.stringify({ errors: [{ status: '503', code: 'UNAVAILABLE', title: 'Unavailable' }] }),
    }));
    await page.goto(tenantPath('/config/profiles'));
    const editor = page.getByTestId('config-editor');
    await expect(editor.getByTestId('error-message')).toBeVisible();
    await expect(editor.getByTestId('empty-state')).toHaveCount(0);
  });

  test('a generated form validates a required value and creates through the common pipeline', async ({ page, request }) => {
    const name = `acc-p219-${randomUUID()}`;
    let id: string | undefined;
    try {
      await page.goto(tenantPath('/config/profiles'));
      const editor = page.getByTestId('config-editor');
      await editor.getByRole('button', { name: /^new$/i }).click();
      const form = editor.getByTestId('config-form');
      const input = form.getByRole('textbox', { name: /^name\b/i });
      await input.fill('');
      await form.getByRole('button', { name: /^save$/i }).click();
      await expect(form).toBeVisible();
      await expect(input).toHaveAttribute('aria-invalid', 'true');
      await input.fill(name);
      await form.getByRole('button', { name: /^save$/i }).click();
      await expect(editor.getByRole('row').filter({ hasText: name })).toBeVisible();
      const stored = await api(request, 'GET', `/api/profiles?filter[name][eq]=${encodeURIComponent(name)}`);
      expect(stored.status).toBe(200);
      const rows = Array.isArray(stored.body.data) ? stored.body.data.filter(isRecord) : [];
      expect(rows).toHaveLength(1);
      id = String(rows[0].id);
      await page.reload();
      await expect(page.getByTestId('config-editor').getByRole('row').filter({ hasText: name })).toBeVisible();
    } finally {
      // Recover by our unique name even when a UI assertion failed after the create committed.
      if (!id) {
        const stored = await api(request, 'GET', `/api/profiles?filter[name][eq]=${encodeURIComponent(name)}`);
        expect(stored.status).toBe(200);
        const rows = Array.isArray(stored.body.data) ? stored.body.data.filter(isRecord) : [];
        expect(rows.length).toBeLessThanOrEqual(1);
        if (rows[0]) id = String(rows[0].id);
      }
      if (id) expect((await api(request, 'DELETE', `/api/profiles/${id}`)).status).toBe(204);
    }
  });
});
