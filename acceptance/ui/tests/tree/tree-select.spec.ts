/**
 * P2.42 — `kn.tree-select`, the control of a hierarchical lookup (kn-dev spec
 * specs/p2/42-tree.md → R24). Kelta Next suite. The record form shows the parent's path and
 * picks a new one from a tree that never offers the record itself or anything under it.
 */
import { api, expect, isRecord, requireSlices, tenantPath, test } from '../../support/ui';
import { forSlice } from '../../support/slices';
import { dropTree, makeTree, type TreeFixture } from '../../support/tree';

test.describe('P2.42 tree select', forSlice('p2/42'), () => {
  requireSlices();
  let fixture: TreeFixture | null = null;
  test.afterEach(async ({ page }) => {
    await dropTree(page.request, fixture);
    fixture = null;
  });

  test('picker excludes self and descendants', async ({ page, data }) => {
    fixture = await makeTree(page.request, data);
    const { folders, ids } = fixture;
    await page.goto(tenantPath(`/app/o/${folders.name}/${ids.Alpha}/edit`));
    const control = page.getByTestId('field-parentFolder-tree-select');
    await expect(page.getByTestId('field-parentFolder-tree-select-path')).toHaveText('Projects');
    await page.getByTestId('field-parentFolder-tree-select-open').click();
    const dialog = page.getByRole('dialog');
    const tree = dialog.getByRole('tree');
    await expect(tree.getByRole('treeitem', { name: /Projects/ })).toBeVisible();
    await dialog.getByTestId(`field-parentFolder-tree-select-tree-toggle-node/${ids.Projects}`).click();
    await expect(tree.getByRole('treeitem', { name: /Projects/ })).toHaveAttribute('aria-expanded', 'true');
    // Alpha is the record being edited: neither it nor Beta under it is offered.
    await expect(tree.getByRole('treeitem', { name: /Alpha/ })).toHaveCount(0);
    await expect(tree.getByRole('treeitem', { name: /Beta/ })).toHaveCount(0);
    await tree.getByRole('treeitem', { name: /Archive/ }).click();
    await page.getByTestId('field-parentFolder-tree-select-confirm').click();
    await expect(page.getByTestId('field-parentFolder-tree-select-path')).toHaveText('Archive');
    await control.page().getByRole('button', { name: /save/i }).click();
    await expect.poll(async () => {
      const reply = await api(page.request, 'GET', `/api/${folders.name}/${ids.Alpha}`);
      const data = isRecord(reply.body.data) ? reply.body.data : {};
      const relationships = isRecord(data.relationships) ? data.relationships : {};
      const parent = isRecord(relationships.parentFolder) ? relationships.parentFolder.data : null;
      return isRecord(parent) ? String(parent.id) : null;
    }).toBe(ids.Archive);
  });
});
