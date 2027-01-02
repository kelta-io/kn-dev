/**
 * Kelta Next suite for `acceptance/ui/shell/` (spec 11 R26, C7; inventory row
 * `shell.setup-hub`). Ports seven of the nine cases of kn-acceptance
 * `ui/tests/admin/setup/setup-home.spec.ts` with the same titles. Entries, pins and recents are
 * keyed by route name (`setup-item-core.collections`), not by sanitized path (spec C7). The seeded hub is
 * columns of links (spec p8/36 R14): the counts and the group tabs are gone with their two cases.
 * Status: not yet run. Environment: see ../../support/ui.ts.
 */
import { api, expect, isRecord, requireSlices, test } from '../../support/ui';
import { forSlice } from '../../support/slices';
import { SetupHubPage } from '../../support/pages';

test.describe('Setup Home', () => {
  requireSlices();

  test('displays setup home page', async ({ page }) => {
    const hub = new SetupHubPage(page);
    await hub.goto();
    await expect(hub.container).toBeVisible();
  });

  test('shows all category cards', async ({ page }) => {
    const hub = new SetupHubPage(page);
    await hub.goto();
    await expect(page.getByTestId('setup-category-dataModel')).toBeVisible();
    await expect(page.getByTestId('setup-category-administration')).toBeVisible();
  });

  test('can search for setup items', async ({ page }) => {
    const hub = new SetupHubPage(page);
    await hub.goto();
    await hub.searchInput.fill('collection');

    await expect(hub.item('core.collections')).toBeVisible();
    await expect(hub.item('core.users')).toBeHidden();
  });

  test('clears search input', async ({ page }) => {
    const hub = new SetupHubPage(page);
    await hub.goto();
    await hub.searchInput.fill('collection');
    await expect(hub.searchInput).toHaveValue('collection');

    await hub.searchClear.click();
    await expect(hub.searchInput).toHaveValue('');
    await expect(hub.item('core.users')).toBeVisible();
  });

  test('navigates to collection settings from setup', async ({ page }) => {
    const hub = new SetupHubPage(page);
    await hub.goto();
    await hub.item('core.collections').click();
    await expect(page).toHaveURL(/\/collections$/);
  });

  test('every page is a link under its category', forSlice('p8/36'), async ({ page }) => {
    const hub = new SetupHubPage(page);
    await hub.goto();
    const model = page.getByTestId('setup-category-dataModel');
    await expect(model.getByRole('heading', { level: 2 })).toBeVisible();
    await expect(model.getByRole('link', { name: 'Collections', exact: true })).toBeVisible();
    // No count, card or group tab; a link holds its title only.
    await expect(page.getByTestId('setup-stats')).toHaveCount(0);
    await expect(hub.container.getByRole('tab')).toHaveCount(0);
    await expect(hub.item('core.collections')).toHaveText('Collections');
  });

  test('a description match shows the description', forSlice('p8/36'), async ({ page }) => {
    const found = await api(page.request, 'GET', '/api/ui-routes?filter[name][eq]=core.collections');
    const row = Array.isArray(found.body.data) ? found.body.data.find(isRecord) : undefined;
    const description = isRecord(row?.attributes) ? String(row.attributes.description ?? '') : '';
    expect(description, 'the seeded route has a description').not.toBe('');
    const hub = new SetupHubPage(page);
    await hub.goto();
    await expect(hub.container.getByText(description)).toHaveCount(0);
    await hub.searchInput.fill(description);
    await expect(hub.item('core.collections')).toBeVisible();
    await expect(hub.container.getByText(description)).toBeVisible();
  });

  test('pinning an item persists across reload', async ({ page }) => {
    const hub = new SetupHubPage(page);
    await hub.goto();
    await hub.clearLocalShortcuts();
    await page.reload();

    await hub.item('core.collections').hover();
    await hub.pin('core.collections').click();
    await expect(hub.pinned('core.collections')).toBeVisible();

    await page.reload();
    await expect(hub.pinned('core.collections')).toBeVisible();
  });

  test('visiting a setup item adds it to recently visited', async ({ page }) => {
    const hub = new SetupHubPage(page);
    await hub.goto();
    await hub.clearLocalShortcuts();
    await page.reload();

    await hub.item('core.collections').click();
    await page.waitForURL(/\/collections$/);
    // The URL moves before the setup chrome has mounted, and the chrome records the visit.
    await expect
      .poll(() => page.evaluate(() => localStorage.getItem('kelta:setup:recent')))
      .toContain('core.collections');

    await hub.goto();
    await expect(hub.recent('core.collections')).toBeVisible();
  });

  test('every hub entry is a route row the user may open', async ({ page }) => {
    // More routes than one page holds.
    const routes: Record<string, unknown>[] = [];
    for (let number = 1; ; number += 1) {
      const read = await api(page.request, 'GET', `/api/ui-routes?page[size]=200&page[number]=${number}`);
      const rows = Array.isArray(read.body.data) ? read.body.data.filter(isRecord) : [];
      routes.push(...rows);
      if (rows.length < 200) break;
    }
    // (review 2026-11-01, finding 13) `systemPermissions`, name → boolean (spec 06 R23), is an
    // attribute of the `principal-permissions` resource (spec p2/40 → `/api/me`).
    const permissions = await api(page.request, 'GET', '/api/me/permissions');
    const resource = isRecord(permissions.body.data) ? permissions.body.data : {};
    const attributes = isRecord(resource.attributes) ? resource.attributes : {};
    const held = isRecord(attributes.systemPermissions) ? attributes.systemPermissions : {};
    expect(Object.keys(held).length, 'systemPermissions in /api/me/permissions').toBeGreaterThan(0);
    // (review 2026-11-01, finding 17) `permissions` is a list; any one of them opens the route.
    const mayOpen = (needed: unknown): boolean =>
      !Array.isArray(needed) || needed.length === 0 || needed.some((name) => typeof name === 'string' && held[name] === true);
    const expected = routes
      .map((row) => (isRecord(row.attributes) ? row.attributes : {}))
      .filter((a) => typeof a.setupCategory === 'string' && a.setupCategory !== '' && a.enabled !== false)
      .filter((a) => mayOpen(a.permissions))
      .map((a) => String(a.name))
      .sort();

    const hub = new SetupHubPage(page);
    await hub.goto();
    const shown = (await page.locator('[data-testid^="setup-item-"]').evaluateAll((items) =>
      items.map((item) => (item.getAttribute('data-testid') ?? '').replace('setup-item-', '')),
    )).sort();
    expect(shown).toEqual(expected);
  });
});
