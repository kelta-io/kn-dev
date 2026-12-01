/**
 * P2.42 — reparenting in the tree (kn-dev spec specs/p2/42-tree.md → R22). Kelta Next suite.
 * Drag and "Move to…" write the node's lookup with a PATCH as the user; the tree moves the node
 * at once and puts it back when the server refuses (here `422 HIERARCHY_CYCLE`, R15).
 */
import { api, type Collection, expect, isRecord, requireSlices, test } from '../../support/ui';
import { forSlice } from '../../support/slices';
import { dropTree, dropView, makeTree, node, treeOf, treeView, viewPath, type TreeFixture, type TreeView } from '../../support/tree';
import type { APIRequestContext } from '@playwright/test';

async function parentOf(request: APIRequestContext, folders: Collection, id: string): Promise<string | null> {
  const reply = await api(request, 'GET', `/api/${folders.name}/${id}`);
  const data = isRecord(reply.body.data) ? reply.body.data : {};
  const relationships = isRecord(data.relationships) ? data.relationships : {};
  const parent = isRecord(relationships.parentFolder) ? relationships.parentFolder.data : null;
  return isRecord(parent) ? String(parent.id) : null;
}

test.describe('P2.42 tree reparent', forSlice('p2/42'), () => {
  requireSlices();
  let fixture: TreeFixture | null = null;
  let view: TreeView | null = null;
  test.afterEach(async ({ page }) => {
    await dropView(page.request, view);
    await dropTree(page.request, fixture);
    view = null;
    fixture = null;
  });

  test('drag and Move to… write the lookup; refused cycle reverts', async ({ page, data }) => {
    fixture = await makeTree(page.request, data);
    const { folders, ids } = fixture;
    view = await treeView(page.request, fixture, { persistKey: '', reparent: true });
    // The page hears no change of the folders, so it keeps the tree it read: the cycle below is
    // one only the server sees. The socket itself stays up: an app view draws once its watch is
    // acked (spec p2/41).
    await page.routeWebSocket(/\/ws\/realtime$/, (ws) => {
      const server = ws.connectToServer();
      ws.onMessage((message) => server.send(message));
      server.onMessage((message) => {
        const text = typeof message === 'string' ? message : message.toString();
        if (text.includes('"record.changed"') && text.includes(`"collection":"${folders.name}"`)) return;
        ws.send(message);
      });
    });
    await page.goto(viewPath(view));
    await page.getByTestId(`view-node-library-tree-toggle-folder/${ids.Projects}`).click();
    await page.getByTestId(`view-node-library-tree-toggle-folder/${ids.Alpha}`).click();

    // Drag: Beta onto Archive.
    await node(page, 'Beta').dragTo(node(page, 'Archive'));
    await expect.poll(() => parentOf(page.request, folders, ids.Beta)).toBe(ids.Archive);
    await expect(node(page, 'Archive')).toHaveAttribute('aria-expanded', 'true');
    await expect(node(page, 'Beta')).toHaveAttribute('aria-level', '2');

    // Move to…: Alpha to the root's Archive, through the dialog's own tree.
    await node(page, 'Alpha').click();
    await page.getByTestId('view-node-library-tree-move').click();
    const dialog = page.getByTestId('view-node-library-tree-move-dialog');
    await expect(dialog).toBeVisible();
    // The moving node is never offered as its own parent.
    await expect(dialog.getByRole('treeitem', { name: /Alpha/ })).toHaveCount(0);
    await dialog.getByRole('treeitem', { name: /Archive/ }).click();
    await page.getByTestId('view-node-library-tree-move-dialog-confirm').click();
    await expect.poll(() => parentOf(page.request, folders, ids.Alpha)).toBe(ids.Archive);

    // Refused: Archive now sits under Projects on the server only, so Projects onto Archive is a cycle.
    const stale = await api(page.request, 'PATCH', `/api/${folders.name}/${ids.Archive}`, {
      data: { type: folders.name, id: ids.Archive, relationships: { parentFolder: { data: { type: folders.name, id: ids.Projects } } } },
    });
    expect(stale.status, stale.text.slice(0, 300)).toBe(200);
    await node(page, 'Projects').dragTo(node(page, 'Archive'));
    await expect(page.getByTestId('view-node-library-tree-move-error')).toBeVisible();
    await expect(node(page, 'Projects')).toHaveAttribute('aria-level', '1');
    expect(await parentOf(page.request, folders, ids.Projects)).toBeNull();
    await expect(treeOf(page).getByRole('treeitem', { name: /Projects/ })).toHaveCount(1);
  });
});
