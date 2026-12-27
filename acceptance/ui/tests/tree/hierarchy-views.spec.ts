/**
 * P2.42 — trees in the app (kn-dev spec specs/p2/42-tree.md → R8, R9, R10, C5). Kelta Next suite.
 * A view's `kn.tree` offers presets (R8). A route's deprecated `kn.record-list` `hierarchy` prop
 * maps onto the tree block (C5): the app home with `hierarchy: tree` keeps its tree beside every
 * app page (R10), and a `hierarchy: scoped` list shows the records under the node selected there
 * (R9). The case points the tenant's home route at the fixture and puts it back afterwards (the
 * suite runs on one worker).
 */
import { api, expect, isRecord, requireSlices, tenantPath, test } from '../../support/ui';
import { forSlice, sliceBuilt } from '../../support/slices';
import { clearTreeState, dropTree, dropView, makeTree, node, storedTreeState, treeOf, treeView, viewPath, type TreeFixture, type TreeView } from '../../support/tree';
import type { APIRequestContext, Locator } from '@playwright/test';

const LIST_ROUTES = { list: 'core.app.records', detail: 'core.app.record', new: 'core.app.record-new', edit: 'core.app.record-edit' };

async function routeRow(request: APIRequestContext, name: string): Promise<{ id: string; target: unknown }> {
  const reply = await api(request, 'GET', `/api/ui-routes?filter[name][eq]=${encodeURIComponent(name)}`);
  const row = Array.isArray(reply.body.data) ? reply.body.data.find(isRecord) : undefined;
  expect(row, `route ${name}`).toBeDefined();
  const attributes = isRecord(row) && isRecord(row.attributes) ? row.attributes : {};
  return { id: String(isRecord(row) ? row.id : ''), target: attributes.target };
}

async function setTarget(request: APIRequestContext, id: string, target: unknown): Promise<void> {
  const reply = await api(request, 'PATCH', `/api/ui-routes/${id}`, { data: { type: 'ui-routes', id, attributes: { target } } });
  expect(reply.status, reply.text.slice(0, 300)).toBe(200);
}

test.describe('P2.42 trees in the app', forSlice('p2/42'), () => {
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

  test('seeded hierarchy view: presets, scoped list, home tree', async ({ page, data }) => {
    fixture = await makeTree(page.request, data);
    const { folders, documents, ids, hierarchy } = fixture;

    // R8: a preset shows a level's nodes of the chosen statuses, with their paths.
    view = await treeView(page.request, fixture, {
      persistKey: '',
      presets: [{ key: 'closed', label: 'Closed folders', level: 'folder', statuses: ['closed'] }],
    });
    await page.goto(viewPath(view));
    await expect(treeOf(page).getByRole('treeitem')).toHaveText([/Archive/, /Projects/]);
    await page.getByTestId('view-node-library-tree-preset').click();
    await page.getByRole('option', { name: 'Closed folders' }).click();
    await expect(node(page, 'Beta')).toBeVisible();
    await expect(node(page, 'Archive')).toBeVisible();
    await expect(node(page, 'Alpha')).toHaveAttribute('aria-expanded', 'true');
    await expect(node(page, 'Notes')).toHaveCount(0);

    // C5, R10, R9: the home route's `hierarchy: tree`, and a scoped list of documents.
    const home = await routeRow(page.request, 'core.app.home');
    const scopedName = `tenant.acc-p242-scoped-${Date.now().toString(36)}`;
    const scopedPath = `/app/acc-p242-${Date.now().toString(36)}`;
    let scoped: string | null = null;
    try {
      await setTarget(page.request, home.id, {
        kind: 'component',
        ref: 'kn.record-list',
        params: { collection: folders.name, hierarchy: 'tree', tree: hierarchy, routes: LIST_ROUTES },
      });
      const made = await api(page.request, 'POST', '/api/ui-routes', {
        data: {
          type: 'ui-routes',
          attributes: {
            name: scopedName,
            path: scopedPath,
            area: 'app',
            chrome: 'app',
            title: 'Scoped documents',
            target: { kind: 'component', ref: 'kn.record-list', params: { collection: documents.name, hierarchy: 'scoped', routes: LIST_ROUTES } },
          },
        },
      });
      expect(made.status, made.text.slice(0, 300)).toBe(201);
      scoped = String(isRecord(made.body.data) ? made.body.data.id : '');

      await clearTreeState(page.request);
      await page.goto(tenantPath('/app/home'));
      const frame = page.getByTestId('hierarchy-frame');
      await expect(frame.getByRole('tree')).toBeVisible();
      await expect(page.getByTestId('hierarchy-select')).toBeVisible();
      if (sliceBuilt('p8/36')) {
        // Spec p8/36 R8: the home tree stays beside the page, inside the frame's page area.
        const at = async (locator: Locator) => (await locator.boundingBox()) ?? { x: -1, y: -1, width: 0, height: 0 };
        const [menu, tree, main] = [await at(page.getByTestId('nav-sidebar')), await at(frame.getByRole('tree')), await at(page.getByRole('main'))];
        expect(tree.x, 'the tree is after the menu').toBeGreaterThanOrEqual(menu.x + menu.width);
        expect(main.x, 'the page is after the tree').toBeGreaterThanOrEqual(tree.x + tree.width);
      }
      await frame.getByTestId(`hierarchy-tree-toggle-folder/${ids.Projects}`).click();
      await frame.getByRole('treeitem', { name: /Alpha/ }).click();
      // Home shows the selected record beside the tree.
      await expect(page.getByRole('heading', { level: 1, name: 'Alpha' })).toBeVisible();

      // The app tree's state is the user's (R25, key `<tree>:app`), so a new page load keeps the choice.
      await expect.poll(async () => (await storedTreeState(page.request))?.[`${hierarchy}:app`]).toMatchObject({ selected: `folder/${ids.Alpha}` });
      // R10: another app page keeps the tree; R9: the scoped list is the documents under the selection.
      await page.goto(tenantPath(scopedPath));
      await expect(page.getByTestId('hierarchy-frame').getByRole('tree')).toBeVisible();
      const rows = page.getByTestId('record-list').getByRole('row');
      await expect(rows.filter({ hasText: 'Plan' })).toHaveCount(1);
      await expect(rows.filter({ hasText: 'Notes' })).toHaveCount(0);
      await page.getByTestId('hierarchy-frame').getByRole('treeitem', { name: /Projects/ }).click();
      await expect(page).toHaveURL(new RegExp(scopedPath));
      await expect(rows.filter({ hasText: 'Notes' })).toHaveCount(1);
      await expect(rows.filter({ hasText: 'Plan' })).toHaveCount(0);
    } finally {
      await setTarget(page.request, home.id, home.target);
      if (scoped !== null) await api(page.request, 'DELETE', `/api/ui-routes/${scoped}`);
    }
  });
});
