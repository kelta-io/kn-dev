/**
 * P2.01 — the API-tokens page (spec: kn-dev/specs/p2/01-pats.md → Shell, R17, C14). A signed-in
 * user creates a token, sees it once, lists and revokes it at `/<slug>/account/tokens` (today
 * `/<slug>/app/api-tokens`).
 *
 * Kelta Next only. Status (2026-11-02): not yet run. Every case is tagged `@p2-01` and skips until
 * slice p2/01 lands (`forSlice('p2/01')`, ../../support/slices.ts); then it is expected to fail
 * until the slice is built.
 *
 * The cases run as the saved admin and revoke every token they make, so the admin stays under
 * `pat.max-live-per-user`. Tokens are never printed. Environment: see ../../support/ui.ts.
 */
import { api, expect, requireSlices, tenantPath, tenantUrlPattern, test, waitForContentReady } from '../../support/ui';
import { TOKEN_SHAPE, mintThroughApi, patName, storedValues } from '../../support/pats';
import { forSlice } from '../../support/slices';

test.describe('API tokens', forSlice('p2/01'), () => {
  requireSlices();

  const made: string[] = [];

  test.afterEach(async ({ request }) => {
    for (const id of made.splice(0)) {
      await api(request, 'DELETE', `/api/me/tokens/${id}`);
    }
  });

  test('creates a token, shows it once and lists it', async ({ page }) => {
    const name = patName('ui');
    await page.goto(tenantPath('/account/tokens'));
    await expect(page.getByRole('heading', { name: 'API tokens' })).toBeVisible();
    await waitForContentReady(page, page.getByTestId('api-tokens-table').or(page.getByTestId('api-tokens-empty')));

    await page.getByTestId('create-api-token-button').click();
    const form = page.getByTestId('create-api-token-dialog');
    await expect(form).toBeVisible();
    await form.getByTestId('api-token-name').fill(name);
    const created = page.waitForResponse(
      (response) => response.request().method() === 'POST' && new URL(response.url()).pathname.endsWith('/api/me/tokens'),
    );
    const sentAt = Date.now();
    await form.getByTestId('create-api-token-submit').click();
    const reply = await created;
    expect(reply.status()).toBe(201);
    const body = (await reply.json()) as { data: { id: string; attributes: { token: string; expiresAt: string } } };
    const { id } = body.data;
    made.push(id);
    const sent = reply.request().postDataJSON() as { data: { attributes: { name: string; expiresAt: string } } };
    expect(sent.data.attributes.name).toBe(name);
    // The default choice is 90 days (or the largest allowed by pat.max-lifetime-days).
    const days = (Date.parse(sent.data.attributes.expiresAt) - sentAt) / 86_400_000;
    expect(days).toBeGreaterThan(89);
    expect(days).toBeLessThanOrEqual(91);

    // Shown once, read-only, with Copy; the token never reaches web storage.
    const shown = page.getByTestId('api-token-created-dialog');
    await expect(shown).toBeVisible();
    await expect(shown).toContainText('Copy this token now. It will not be shown again.');
    const value = shown.getByTestId('api-token-value');
    await expect(value).toHaveValue(TOKEN_SHAPE);
    await expect(value).toHaveAttribute('readonly', /.*/);
    await expect(shown.getByTestId('copy-api-token-button')).toBeVisible();
    const token = await value.inputValue();
    await shown.getByTestId('api-token-created-done').click();
    await expect(shown).toHaveCount(0);
    expect((await storedValues(page)).some((stored) => stored.includes(token))).toBe(false);

    // The list has the row: name and prefix, never the token.
    const row = page.getByTestId(`api-token-row-${id}`);
    await expect(row).toBeVisible();
    await expect(row).toContainText(name);
    await expect(row).toContainText(token.slice(0, 8));
    await expect(row).toContainText('Never');
    expect((await page.content()).includes(token)).toBe(false);

    // A reload shows the same row and still no token.
    await page.reload();
    await expect(page.getByTestId(`api-token-row-${id}`)).toBeVisible();
    expect((await page.content()).includes(token)).toBe(false);
  });

  test('revokes a token after confirmation', async ({ page, request }) => {
    const name = patName('ui-revoke');
    const id = await mintThroughApi(request, '/api/me/tokens', name);
    made.push(id);
    await page.goto(tenantPath('/account/tokens'));
    const row = page.getByTestId(`api-token-row-${id}`);
    await waitForContentReady(page, row);
    await expect(row).toContainText(name);

    await row.getByTestId(`revoke-api-token-${id}`).click();
    const revoked = page.waitForResponse(
      (response) => response.request().method() === 'DELETE' && new URL(response.url()).pathname.endsWith(`/api/me/tokens/${id}`),
    );
    await page.getByTestId('revoke-api-token-confirm').click();
    expect((await revoked).status()).toBe(204);
    made.splice(made.indexOf(id), 1);
    await expect(page.getByTestId(`api-token-row-${id}`)).toHaveCount(0);
    const list = await api(request, 'GET', '/api/me/tokens');
    expect(list.text.includes(id)).toBe(false);
  });

  test('the user menu opens the API tokens page', async ({ page }) => {
    await page.goto(tenantPath('/'));
    await page.getByTestId('user-menu-button').click();
    await page.getByTestId('api-tokens-menu-item').click();
    await expect(page).toHaveURL(tenantUrlPattern('/account/tokens'));
    await expect(page.getByRole('heading', { name: 'API tokens' })).toBeVisible();
  });
});
