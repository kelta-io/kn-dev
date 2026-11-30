/**
 * P2.42 — `kn.tree` in a view (kn-dev spec specs/p2/42-tree.md → R1, R2, R5, R19; inventory row
 * `shell.tree`). Kelta Next suite. Fixture: ../../support/tree.ts.
 */
import { expect, requireSlices, test } from '../../support/ui';
import { forSlice } from '../../support/slices';
import { dropTree, dropView, makeTree, node, recordReads, treeOf, treeView, viewPath, type TreeFixture, type TreeView } from '../../support/tree';

test.describe('P2.42 tree render', forSlice('p2/42'), () => {
  requireSlices();
  let fixture: TreeFixture | null = null;
  let view: TreeView | null = null;
  test.afterEach(async ({ page }) => {
    await dropView(page.request, view);
    await dropTree(page.request, fixture);
    view = null;
    fixture = null;
  });

  test('expands, sorts, keyboard and aria', async ({ page, data }) => {
    fixture = await makeTree(page.request, data);
    view = await treeView(page.request, fixture, { persistKey: '' });
    const folderReads = recordReads(page, fixture.folders.name);
    const documentReads = recordReads(page, fixture.documents.name);
    await page.goto(viewPath(view));
    const tree = treeOf(page);
    await expect(tree).toHaveAccessibleName('Library');
    // R1: the root level only, sorted by its sort field; nothing under a node is read yet.
    await expect(tree.getByRole('treeitem')).toHaveText([/Archive/, /Projects/]);
    expect(folderReads[0] && new URL(folderReads[0].url()).searchParams.get('filter[parentFolder][isnull]')).toBe('true');
    expect(documentReads).toHaveLength(0);
    // R2: child counts decide the expander: Archive holds nothing.
    await expect(node(page, 'Projects')).toHaveAttribute('aria-expanded', 'false');
    await expect(node(page, 'Archive')).not.toHaveAttribute('aria-expanded');
    await expect(node(page, 'Projects')).toHaveAttribute('aria-level', '1');
    await expect(node(page, 'Projects')).toHaveAttribute('aria-setsize', '2');
    // R19: the WAI-ARIA tree keys.
    await tree.focus();
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('ArrowRight');
    await expect(node(page, 'Projects')).toHaveAttribute('aria-expanded', 'true');
    await expect(node(page, 'Alpha')).toHaveAttribute('aria-level', '2');
    await expect(node(page, 'Notes')).toHaveAttribute('aria-level', '2');
    const last = documentReads.at(-1);
    expect(last && new URL(last.url()).searchParams.get('filter[folder][eq]')).toBe(fixture.ids.Projects);
    await page.keyboard.press('ArrowRight');
    await page.keyboard.press('Enter');
    await expect(node(page, 'Alpha')).toHaveAttribute('aria-selected', 'true');
    await page.keyboard.press('ArrowLeft');
    await page.keyboard.press('ArrowLeft');
    await page.keyboard.press('ArrowLeft');
    await expect(node(page, 'Projects')).toHaveAttribute('aria-expanded', 'false');
    await page.keyboard.press('Home');
    await page.keyboard.press('End');
    await page.keyboard.press('a');
    await page.keyboard.press('Enter');
    await expect(node(page, 'Archive')).toHaveAttribute('aria-selected', 'true');
  });

  test('breadcrumbs select an ancestor', async ({ page, data }) => {
    fixture = await makeTree(page.request, data);
    view = await treeView(page.request, fixture, { persistKey: '', breadcrumbs: true });
    await page.goto(viewPath(view));
    await page.getByTestId(`view-node-library-tree-toggle-folder/${fixture.ids.Projects}`).click();
    await page.getByTestId(`view-node-library-tree-toggle-folder/${fixture.ids.Alpha}`).click();
    await node(page, 'Beta').click();
    // R5: the selected node's path, root first.
    const crumbs = page.getByTestId('view-node-library-tree-breadcrumbs');
    await expect(crumbs).toContainText('Projects');
    await expect(crumbs).toContainText('Alpha');
    await expect(crumbs).toContainText('Beta');
    await crumbs.getByRole('button', { name: 'Projects' }).click();
    await expect(node(page, 'Projects')).toHaveAttribute('aria-selected', 'true');
    await expect(crumbs).not.toContainText('Beta');
  });
});
