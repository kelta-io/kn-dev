/**
 * P2.01 — an admin manages a user's API tokens from the user page (spec:
 * kn-dev/specs/p2/01-pats.md → Shell, action `core.users.api-tokens`, R18, C14). Today a form on
 * the user detail page; here a dialog action of `core.users.detail`.
 *
 * Kelta Next only. Status (2026-11-02): on a local p2/01 stack the case stopped before the dialog:
 * the setup bundle's user page answered "Collection not found" (its collection read predates spec
 * p2/40; spec p2/01 §9). Every case is tagged `@p2-01` and skips until the stack has slice p2/01
 * (`forSlice('p2/01')`, ../../support/slices.ts).
 *
 * The user is made through the API and deactivated after the test (users are never deleted, spec
 * p1/06 C12); deactivation also revokes its tokens. Tokens are never printed. Environment: see
 * ../../support/ui.ts.
 */
import { api, expect, isRecord, requireSlices, tenantPath, test, uniqueEmail, waitForContentReady } from '../../support/ui';
import { RecordDetailPage } from '../../support/pages';
import { TOKEN_SHAPE, patName, storedValues } from '../../support/pats';
import { forSlice } from '../../support/slices';

test.describe("A user's API tokens", forSlice('p2/01'), () => {
  requireSlices('07');

  test("an admin creates and revokes a user's token from the user page", async ({ page, request, data }) => {
    // A Standard User made through the API (the users form is spec p1/11's).
    const profiles = await api(request, 'GET', `/api/profiles?filter[name][eq]=${encodeURIComponent('Standard User')}`);
    const profile = Array.isArray(profiles.body.data) ? profiles.body.data.find(isRecord) : undefined;
    expect(profile, profiles.text.slice(0, 300)).toBeDefined();
    const email = uniqueEmail('pat');
    data.trackUser(email);
    const made = await api(request, 'POST', '/api/users', {
      data: {
        type: 'users',
        attributes: { email, firstName: 'Acc', lastName: 'P201' },
        // The profile is a relationship (spec p2/40).
        relationships: { profileId: { data: { type: 'profiles', id: String(profile?.id) } } },
      },
    });
    expect(made.status, made.text.slice(0, 300)).toBe(201);
    const userId = String((made.body.data as Record<string, unknown>).id);

    await page.goto(tenantPath(`/users/${userId}`));
    const detail = new RecordDetailPage(page);
    await waitForContentReady(page, detail.fieldValues);
    await detail.action(/api tokens/i);
    const tokens = page.getByTestId('user-api-tokens-dialog');
    await expect(tokens).toBeVisible();

    // Create: POST /api/admin/users/{id}/tokens; the token is shown once in the dialog.
    const name = patName('ui-admin');
    await tokens.getByTestId('create-user-api-token-button').click();
    await tokens.getByTestId('user-api-token-name').fill(name);
    const created = page.waitForResponse(
      (response) =>
        response.request().method() === 'POST' && new URL(response.url()).pathname.endsWith(`/api/admin/users/${userId}/tokens`),
    );
    await tokens.getByTestId('create-user-api-token-submit').click();
    const reply = await created;
    expect(reply.status()).toBe(201);
    const id = ((await reply.json()) as { data: { id: string } }).data.id;
    const value = tokens.getByTestId('user-api-token-value');
    await expect(value).toHaveValue(TOKEN_SHAPE);
    await expect(tokens.getByTestId('copy-user-api-token-button')).toBeVisible();
    const token = await value.inputValue();
    expect((await storedValues(page)).some((stored) => stored.includes(token))).toBe(false);

    // The row is listed; revoke asks for confirmation, then DELETE answers 204.
    const row = tokens.getByTestId(`user-api-token-row-${id}`);
    await expect(row).toBeVisible();
    await expect(row).toContainText(name);
    await row.getByTestId(`revoke-user-api-token-${id}`).click();
    const revoked = page.waitForResponse(
      (response) =>
        response.request().method() === 'DELETE' &&
        new URL(response.url()).pathname.endsWith(`/api/admin/users/${userId}/tokens/${id}`),
    );
    await page.getByTestId('revoke-user-api-token-confirm').click();
    expect((await revoked).status()).toBe(204);
    await expect(tokens.getByTestId(`user-api-token-row-${id}`)).toHaveCount(0);
  });
});
