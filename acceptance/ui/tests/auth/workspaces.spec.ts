/**
 * Kelta Next suite for kn-acceptance `kn/ui/auth/` (spec 11 R10, R14, R16). Ports gate cases 8–9
 * of kn-acceptance `ui/tests/auth/workspaces.spec.ts` with the same titles, plus the bare-origin
 * chooser (spec Q2), which the reference could only unit-test.
 * Status: not yet run. Environment: see ../../support/ui.ts.
 *
 * The second workspace is only remembered by this browser: `acc-p111-other` need not exist.
 * Writing `kelta_auth_tokens:<slug>` for it is one of the three places a test writes the
 * shell's session format (spec Sign-in), as the reference does.
 */
import { SLUG, UI_BASE_URL, expect, requireSlices, tenantPath, test } from '../../support/ui';

const OTHER = 'acc-p111-other';
/** A slug that matches spec 06's pattern and names no workspace. */
const MISSING = 'acc-p111-missing';

test.describe('Workspace sessions', () => {
  requireSlices();

  test('a new tab reuses the signed-in session', async ({ page, context }) => {
    await page.goto(tenantPath('/app'));
    await expect(page).not.toHaveURL(/\/login/);

    const second = await context.newPage();
    await second.goto(tenantPath('/app'));
    await expect(second).toHaveURL(new RegExp(`/${SLUG}/app`));
    await expect(second).not.toHaveURL(/\/login/);
    await expect(second.getByTestId('user-menu-button')).toBeVisible();
    await second.close();
  });

  test('the user menu offers other remembered workspaces and marks live sessions', async ({ page }) => {
    await page.goto(tenantPath('/app'));
    await expect(page).not.toHaveURL(/\/login/);

    await page.evaluate(({ other, slug }) => {
      const now = new Date().toISOString();
      const remembered = JSON.parse(localStorage.getItem('kelta_recent_tenants') ?? '[]') as unknown[];
      localStorage.setItem(
        'kelta_recent_tenants',
        JSON.stringify([{ slug: other, name: 'Other Workspace', users: [], lastUsedAt: now }, ...remembered]),
      );
      // (review 2026-11-01, finding 2) Live: an expired access token, a refresh not yet expired.
      // The refresh token itself is a cookie the shell never sees. Spec 11 → Session storage:
      // the stored session also names its issuer, here the other workspace's under this one's base.
      const own = JSON.parse(localStorage.getItem(`kelta_auth_tokens:${slug}`) ?? '{}') as { issuer?: string };
      const issuer = String(own.issuer ?? '').replace(/[^/]+$/, other);
      localStorage.setItem(
        `kelta_auth_tokens:${other}`,
        JSON.stringify({ accessToken: 'x', idToken: 'x', expiresAt: 0, refreshExpiresAt: Date.now() + 3_600_000, issuer }),
      );
    }, { other: OTHER, slug: SLUG });
    await page.reload();

    await page.getByTestId('user-menu-button').click();
    await page.getByTestId('switch-workspace-trigger').click();

    const other = page.getByTestId(`switch-workspace-${OTHER}`);
    await expect(other).toBeVisible();
    await expect(other).toContainText('Other Workspace');
    await expect(other.getByLabel('Signed in')).toBeVisible();
    await expect(page.getByTestId('all-workspaces-menu-item')).toBeVisible();
    await expect(page.getByTestId(`switch-workspace-${SLUG}`)).toHaveCount(0);
  });

  test('the bare origin lists remembered workspaces', async ({ page }) => {
    // Signing in (auth.setup.ts) remembered this workspace.
    await page.goto('/');

    const entry = page.getByTestId(`recent-tenant-${SLUG}`);
    await expect(entry).toBeVisible();
    await expect(entry.getByLabel('Signed in')).toBeVisible();
    // A way to enter any workspace by its slug.
    await expect(page.getByRole('textbox', { name: /workspace/i })).toBeVisible();

    await entry.click();
    await expect(page).toHaveURL(new RegExp(`/${SLUG}/app`));
  });

  test('a mistyped workspace shows not found in the chooser', async ({ page }) => {
    // (review 2026-11-01, finding 11) The chooser checks the slug anonymously before it
    // navigates; a 404 stays on the chooser instead of landing on the edge's JSON.
    await page.goto('/');
    const check = page.waitForResponse((response) => new URL(response.url()).pathname === `/${MISSING}/api/tenants`);
    await page.getByRole('textbox', { name: /workspace/i }).fill(MISSING);
    await page.getByRole('button', { name: /go to workspace/i }).click();

    const reply = await check;
    expect(reply.status()).toBe(404);
    expect(reply.request().headers().authorization).toBeUndefined();
    await expect(page.getByTestId('workspace-not-found')).toBeVisible();
    expect(page.url()).toBe(`${UI_BASE_URL}/`);
  });
});
