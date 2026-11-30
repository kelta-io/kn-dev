/**
 * P2.42 — the user's tree state (kn-dev spec specs/p2/42-tree.md → R4, R25, C9). Kelta Next suite.
 * Expansion, selection and scroll are the user setting `ui.tree.state` (through
 * `/api/me/setting-values`), so they survive a reload and reach a second browser; nothing is
 * kept in browser storage.
 */
import { expect, newCapturedContext, requireSlices, STORAGE, test, UI_BASE_URL } from '../../support/ui';
import { forSlice } from '../../support/slices';
import { clearTreeState, dropTree, dropView, makeTree, node, storedTreeState, treeView, viewPath, type TreeFixture, type TreeView } from '../../support/tree';

test.describe('P2.42 tree state', forSlice('p2/42'), () => {
  requireSlices();
  let fixture: TreeFixture | null = null;
  let view: TreeView | null = null;
  test.afterEach(async ({ page }) => {
    await dropView(page.request, view);
    await dropTree(page.request, fixture);
    await clearTreeState(page.request);
    view = null;
    fixture = null;
  });

  test('selection and expansion survive reload and a second browser', async ({ page, data, browser }) => {
    fixture = await makeTree(page.request, data);
    view = await treeView(page.request, fixture);
    await clearTreeState(page.request);
    await page.goto(viewPath(view));
    await page.getByTestId(`view-node-library-tree-toggle-folder/${fixture.ids.Projects}`).click();
    await node(page, 'Alpha').click();
    await expect(node(page, 'Alpha')).toHaveAttribute('aria-selected', 'true');
    // R25: written as the user's setting, under the hierarchy's name.
    const hierarchy = fixture.hierarchy;
    await expect
      .poll(async () => (await storedTreeState(page.request))?.[hierarchy])
      .toMatchObject({ selected: `folder/${fixture.ids.Alpha}`, expanded: [`folder/${fixture.ids.Projects}`] });
    expect(await page.evaluate(() => JSON.stringify({ ...localStorage })), 'no tree state in browser storage').not.toContain(hierarchy);
    await page.reload();
    await expect(node(page, 'Projects')).toHaveAttribute('aria-expanded', 'true');
    await expect(node(page, 'Alpha')).toHaveAttribute('aria-selected', 'true');
    // R4, C9: a second browser of the same user (its sign-in only: the storage saved before this
    // test, with no tree state in it) starts from the same state.
    const second = await newCapturedContext(browser, { baseURL: UI_BASE_URL, storageState: STORAGE.admin });
    try {
      const other = await second.newPage();
      await other.goto(viewPath(view));
      await expect(node(other, 'Projects')).toHaveAttribute('aria-expanded', 'true');
      await expect(node(other, 'Alpha')).toHaveAttribute('aria-selected', 'true');
    } finally {
      await second.close();
    }
  });
});
