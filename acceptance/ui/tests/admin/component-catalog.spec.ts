import { newCapturedContext } from '../../support/ui';
/**
 * P2.09 — the component catalog page (spec: kn-dev/specs/p2/09-component-catalog.md → The catalog
 * page; §6 R3, R6–R8, C6, C7, D5, Q1). An admin finds Components in the setup hub, searches the
 * list (`kn.record-list` over `components`) and reads a component's props, events, slots, test ids,
 * accessibility notes and dependants on `core.component-detail`. No page's code carries a
 * descriptor; a member cannot open the page.
 *
 * Kelta Next only. Status (2026-11-02): written with the spec; not yet run. Every case is tagged
 * `@p2-09` and skips until slice p2/09 is built (`forSlice('p2/09')`, ../../support/slices.ts). The
 * page is `setup` bundle code, so the cases also need slice p2/09a; "lists what uses a component"
 * needs slice p2/08's config graph. Environment: see ../../support/ui.ts.
 */
import AxeBuilder from '@axe-core/playwright';
import type { APIRequestContext, Page } from '@playwright/test';

import { SetupHubPage } from '../../support/pages';
import { NOT_FOUND_DESCRIPTION, RequestLog } from '../../support/setup-mfe';
import { forSlice } from '../../support/slices';
import {
  MEMBER,
  STORAGE,
  WAITS,
  api,
  expect,
  isRecord,
  requireSlices,
  tenantPath,
  test,
  waitForContentReady,
} from '../../support/ui';

interface Entry {
  readonly id: string;
  readonly attributes: Record<string, unknown>;
}

/** The `components` row with `key`, through the API. */
async function entryOf(request: APIRequestContext, key: string): Promise<Entry> {
  const reply = await api(request, 'GET', `/api/components?filter[key][eq]=${encodeURIComponent(key)}`);
  expect(reply.status, reply.text).toBe(200);
  const rows = Array.isArray(reply.body.data) ? reply.body.data.filter(isRecord) : [];
  expect(rows.length, `one component ${key}`).toBe(1);
  return { id: String(rows[0].id), attributes: isRecord(rows[0].attributes) ? rows[0].attributes : {} };
}

/** `/components/:id`: `core.component-detail`. */
async function openDetail(page: Page, entry: Entry): Promise<void> {
  await page.goto(tenantPath(`/components/${entry.id}`));
  await waitForContentReady(page, page.getByTestId('component-summary'));
}

/** Collects the text of every JavaScript response the page receives from now on. */
class ScriptBodies {
  private readonly pending: Promise<string>[] = [];

  constructor(page: Page) {
    page.on('response', (response) => {
      const type = response.headers()['content-type'] ?? '';
      if (type.includes('javascript')) {
        this.pending.push(response.text().catch(() => ''));
      }
    });
  }

  async all(): Promise<string[]> {
    return Promise.all(this.pending);
  }
}

test.describe('P2.09 component catalog page', forSlice('p2/09'), () => {
  requireSlices();

  test('an admin finds Components under User interface', async ({ page }) => {
    // R6, C6: the seeded category and route; the list is kn.record-list over `components`
    const hub = new SetupHubPage(page);
    await hub.goto();
    const category = page.getByTestId('setup-category-userInterface');
    await expect(category).toBeVisible();
    await category.getByTestId('setup-item-core.components').click();
    await expect(page).toHaveURL(/\/components$/);
    await waitForContentReady(page, page.getByTestId('record-list'));

    await page.getByTestId('search-input').fill('Record list');
    await expect(page.getByTestId('row-0')).toContainText('kn.record-list');
    // read-only collection: no New, no row actions
    await expect(page.getByTestId('new-button')).toHaveCount(0);
    await expect(page.getByTestId('edit-button-0')).toHaveCount(0);
    await expect(page.getByTestId('delete-button-0')).toHaveCount(0);

    await page.getByTestId('row-0').click();
    await expect(page).toHaveURL(/\/components\/com_[0-9A-Za-z]{22}$/);
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('Record list');
  });

  test('the detail page documents a component', async ({ page, request }) => {
    // R3, R7, R8, C6: every section, from the descriptor the API serves
    const entry = await entryOf(request, 'kn.record-list');
    await openDetail(page, entry);
    await expect(page.getByRole('heading', { level: 1 })).toHaveText(String(entry.attributes.displayName));

    const summary = page.getByTestId('component-summary');
    await expect(summary).toContainText('kn.record-list');
    await expect(summary).toContainText(String(entry.attributes.version));
    await expect(summary).toContainText("import { RecordList } from '@kn/blocks'");

    const props = page.getByTestId('component-props');
    await expect(props.getByTestId('prop-collection')).toBeVisible();
    await expect(props.getByTestId('prop-routes')).toBeVisible();
    await expect(props.getByTestId('prop-routes.list')).toBeVisible();
    await expect(props.getByTestId('prop-rowActions')).toBeVisible();

    const testIds = page.getByTestId('component-test-ids');
    await expect(testIds).toContainText('record-list');
    await expect(testIds).toContainText('row-{index}');

    const a11y = entry.attributes.a11y as Record<string, unknown>;
    await expect(page.getByTestId('component-a11y')).toContainText(String(a11y.pattern));

    // kn.record-list has no events and no slots
    await expect(page.getByTestId('component-events')).toContainText('None');
    await expect(page.getByTestId('component-slots')).toContainText('None');
  });

  test('a code-only component says so', async ({ page, request }) => {
    // C5 on the page: no placement, but an import line and its event and slot. kn.button has a
    // view placement in the catalog now, so the example is kn.dialog.
    const entry = await entryOf(request, 'kn.dialog');
    await openDetail(page, entry);
    await expect(page.getByTestId('component-summary')).toContainText('Code only');
    await expect(page.getByTestId('component-summary')).toContainText("import { Dialog } from '@kn/ui'");
    await expect(page.getByTestId('component-events').getByTestId('event-openChange')).toContainText('onOpenChange');
    await expect(page.getByTestId('component-slots').getByTestId('slot-children')).toBeVisible();
  });

  test('the detail page lists what uses a component', async ({ page, request }) => {
    // D5: spec p2/08's dependants of `components/kn.record-list` include core's records route
    const entry = await entryOf(request, 'kn.record-list');
    await openDetail(page, entry);
    const usedBy = page.getByTestId('component-used-by');
    await expect(usedBy).toContainText('core.app.records');
    await expect(usedBy).toContainText('core.collections');
  });

  test("no page's code carries a descriptor", async ({ page, request, browser }) => {
    // C7: descriptors come from the API; neither the shell nor the setup bundle holds one. The
    // sentinel is kn.record-list's description, which only its descriptor holds.
    const entry = await entryOf(request, 'kn.record-list');
    const sentinel = String(entry.attributes.description ?? '');
    expect(sentinel.length, "kn.record-list's description").toBeGreaterThan(20);

    const adminScripts = new ScriptBodies(page);
    await page.goto(tenantPath('/components'));
    await waitForContentReady(page, page.getByTestId('record-list'));
    await openDetail(page, entry);
    await expect(page.getByTestId('component-summary')).toContainText(sentinel);
    for (const body of await adminScripts.all()) {
      expect(body.includes(sentinel), 'a JavaScript response of the admin walk holds a descriptor').toBe(false);
    }

    test.skip(MEMBER === null, WAITS.member);
    const context = await newCapturedContext(browser, { storageState: STORAGE.member, baseURL: new URL(page.url()).origin });
    const memberPage = await context.newPage();
    const memberScripts = new ScriptBodies(memberPage);
    await memberPage.goto(tenantPath('/app/home'));
    await expect(memberPage.getByTestId('user-menu-button')).toBeVisible();
    for (const body of await memberScripts.all()) {
      expect(body.includes(sentinel), "a JavaScript response of the member's walk holds a descriptor").toBe(false);
    }
    await context.close();
  });

  test('the catalog pages have no serious axe violation', async ({ page, request }) => {
    // R8: the list and a detail page
    const entry = await entryOf(request, 'kn.record-list');
    for (const path of ['/components', `/components/${entry.id}`]) {
      await page.goto(tenantPath(path));
      await expect(page.getByRole('heading', { level: 1 }), path).toBeVisible();
      await expect(page.locator('[aria-busy="true"]'), path).toHaveCount(0);
      const results = await new AxeBuilder({ page })
        .withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa'])
        .analyze();
      const blocking = results.violations
        .filter((violation) => violation.impact === 'serious' || violation.impact === 'critical')
        .map((violation) => `${violation.id}: ${violation.nodes.map((node) => node.target.join(' ')).join(', ')}`);
      expect(blocking, path).toEqual([]);
    }
  });
});

test.describe('P2.09 component catalog page (member)', forSlice('p2/09'), () => {
  requireSlices();
  test.skip(MEMBER === null, WAITS.member);
  test.use({ storageState: STORAGE.member });

  test('a member gets not-found for the catalog', async ({ page }) => {
    // Q1 (VIEW_SETUP), spec p2/09a C3: the route is not in a member's table, and nothing loads
    const requests = new RequestLog(page);
    await page.goto(tenantPath('/components'));
    await expect(page).toHaveURL(/\/components$/);
    const notFound = page.getByTestId('not-found-page');
    await expect(notFound).toBeVisible();
    await expect(notFound).toContainText(NOT_FOUND_DESCRIPTION);
    expect(requests.setup(), 'requests under /ui/setup/').toEqual([]);
  });
});
