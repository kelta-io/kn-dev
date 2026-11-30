/**
 * P2.42 — `checkbox` selection (kn-dev spec specs/p2/42-tree.md → R21). Kelta Next suite.
 * Checking a node checks its loaded descendants; the selection is partial while some are not
 * loaded, and the node shows mixed.
 */
import { expect, requireSlices, test } from '../../support/ui';
import { forSlice } from '../../support/slices';
import { dropTree, dropView, makeTree, node, treeView, viewPath, type TreeFixture, type TreeView } from '../../support/tree';

test.describe('P2.42 tree selection', forSlice('p2/42'), () => {
  requireSlices();
  let fixture: TreeFixture | null = null;
  let view: TreeView | null = null;
  test.afterEach(async ({ page }) => {
    await dropView(page.request, view);
    await dropTree(page.request, fixture);
    view = null;
    fixture = null;
  });

  test('checkbox checks loaded descendants and marks partial', async ({ page, data }) => {
    fixture = await makeTree(page.request, data);
    view = await treeView(page.request, fixture, { persistKey: '', selection: 'checkbox' });
    await page.goto(viewPath(view));
    await page.getByTestId(`view-node-library-tree-toggle-folder/${fixture.ids.Projects}`).click();
    await expect(node(page, 'Alpha')).toBeVisible();
    await node(page, 'Projects').click();
    await expect(node(page, 'Projects')).toHaveAttribute('aria-checked', 'true');
    await expect(node(page, 'Alpha')).toHaveAttribute('aria-checked', 'true');
    await expect(node(page, 'Notes')).toHaveAttribute('aria-checked', 'true');
    // Alpha's own children are not loaded yet: unchecking Notes leaves Projects mixed.
    await node(page, 'Notes').click();
    await expect(node(page, 'Notes')).toHaveAttribute('aria-checked', 'false');
    await expect(node(page, 'Projects')).toHaveAttribute('aria-checked', 'mixed');
    await expect(node(page, 'Archive')).toHaveAttribute('aria-checked', 'false');
  });
});
