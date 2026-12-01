/**
 * P2.42 — `kn.tree` search (kn-dev spec specs/p2/42-tree.md → R3, R20). Kelta Next suite.
 * Search runs on the server: one request per search field per level, each hit shown under its
 * ancestors (read by `ancestorsOf`), up to `searchLimit` per level.
 */
import { expect, requireSlices, test } from '../../support/ui';
import { forSlice } from '../../support/slices';
import { dropTree, dropView, makeTree, node, recordReads, treeOf, treeView, viewPath, type TreeFixture, type TreeView } from '../../support/tree';

test.describe('P2.42 tree search', forSlice('p2/42'), () => {
  requireSlices();
  let fixture: TreeFixture | null = null;
  let view: TreeView | null = null;
  test.afterEach(async ({ page }) => {
    await dropView(page.request, view);
    await dropTree(page.request, fixture);
    view = null;
    fixture = null;
  });

  test('server search shows hits with their paths', async ({ page, data }) => {
    fixture = await makeTree(page.request, data);
    view = await treeView(page.request, fixture, { persistKey: '', searchLimit: 1 });
    const documentReads = recordReads(page, fixture.documents.name);
    const folderReads = recordReads(page, fixture.folders.name);
    await page.goto(viewPath(view));
    await expect(treeOf(page).getByRole('treeitem')).toHaveCount(2);
    // A code of a document three levels down: found on the server, shown under its path.
    await page.getByTestId('view-node-library-tree-search').fill('bgt');
    await expect(node(page, 'Budget')).toBeVisible();
    await expect(node(page, 'Projects')).toHaveAttribute('aria-expanded', 'true');
    await expect(node(page, 'Alpha')).toHaveAttribute('aria-expanded', 'true');
    await expect(node(page, 'Beta')).toHaveAttribute('aria-expanded', 'true');
    await expect(node(page, 'Archive')).toHaveCount(0);
    const searched = documentReads.filter((request) => new URL(request.url()).searchParams.has('filter[code][icontains]'));
    expect(searched).toHaveLength(1);
    expect(new URL(searched[0].url()).searchParams.get('filter[code][icontains]')).toBe('bgt');
    expect(folderReads.some((request) => new URL(request.url()).searchParams.has('filter[parentFolder][ancestorsOf]'))).toBe(true);
    // R20: `searchLimit` caps each level's hits and says so.
    await page.getByTestId('view-node-library-tree-search').fill('a');
    await expect(page.getByTestId('view-node-library-tree-truncated')).toBeVisible();
    await page.getByTestId('view-node-library-tree-search').fill('zzz-no-such-node');
    await expect(page.getByTestId('view-node-library-tree-no-matches')).toBeVisible();
    await page.getByTestId('view-node-library-tree-search').fill('');
    await expect(treeOf(page).getByRole('treeitem')).toHaveText([/Archive/, /Projects/]);
  });
});
