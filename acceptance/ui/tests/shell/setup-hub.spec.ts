/**
 * Kelta Next suite for `acceptance/ui/shell/` (spec 11 R26, C7; inventory row
 * `shell.setup-hub`). Ports the nine cases of kn-acceptance
 * `ui/tests/admin/setup/setup-home.spec.ts` with the same titles. Entries, pins and recents are
 * keyed by route name (`setup-item-core.collections`), not by sanitized path (spec C7).
 * Status: not yet run. Environment: see ../../support/ui.ts.
 */
import { WAITS, api, expect, isRecord, requireSlices, test } from '../../support/ui';
import { sliceBuilt } from '../../support/slices';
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

  test('shows quick stats section', async ({ page }) => {
    const hub = new SetupHubPage(page);
    await hub.goto();
    await expect(hub.stats).toBeVisible();
    // The seeded stats: collections and users (spec Seeded routes, core.setup params).
    await expect(hub.stats.locator('> *')).toHaveCount(2);
  });

  test('filter tab narrows the visible groups', async ({ page }) => {
    const categories = await api(page.request, 'GET', '/api/ui-setup-categories?page[size]=200');
    const rows = (Array.isArray(categories.body.data) ? categories.body.data : []).filter(isRecord);
    const groupOf = (row: Record<string, unknown>) => (isRecord(row.attributes) ? String(row.attributes.group) : '');
    const groups = new Set(rows.map(groupOf));
    // The package seeds one group (`core`); a module adds its own. From p2/41 the categories are
    // tenant rows (spec p2/41 C8), so the case moves one into a group of its own and puts it back.
    const moved = groups.size < 2 && sliceBuilt('p2/41') ? rows.at(-1) : undefined;
    test.skip(groups.size < 2 && moved === undefined, WAITS.secondGroup);
    const regroup = async (row: Record<string, unknown>, group: string): Promise<void> => {
      const path = `/api/ui-setup-categories/${String(row.id)}`;
      const current = await api(page.request, 'GET', path);
      const reply = await api(page.request, 'PATCH', path,
        { data: { type: 'ui-setup-categories', id: String(row.id), attributes: { group } } },
        { 'If-Match': current.headers.etag ?? '' });
      expect(reply.status, `regroup ${String(row.id)}`).toBe(200);
    };
    if (moved !== undefined) {
      await regroup(moved, 'acc-second');
      groups.add('acc-second');
    }
    try {
      const [first, ...others] = [...groups] as [string, ...string[]];
      const hub = new SetupHubPage(page);
      await hub.goto();
      for (const group of groups) {
        await expect(hub.group(group)).toBeVisible();
      }
      await hub.filterTab(first).click();
      await expect(hub.group(first)).toBeVisible();
      for (const group of others) {
        await expect(hub.group(group)).toBeHidden();
      }
    } finally {
      if (moved !== undefined) await regroup(moved, groupOf(moved));
    }
  });

  test('pinning an item persists across reload', async ({ page }) => {
    const hub = new SetupHubPage(page);
    await hub.goto();
    await hub.clearLocalShortcuts();
    await page.reload();

    await page.getByTestId('setup-category-dataModel').hover();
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
    const routes = await api(page.request, 'GET', '/api/ui-routes?page[size]=200');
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
    const expected = (Array.isArray(routes.body.data) ? routes.body.data : [])
      .filter(isRecord)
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
