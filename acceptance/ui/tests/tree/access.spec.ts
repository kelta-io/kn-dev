/**
 * P2.42 — the tree reads as the user (kn-dev spec specs/p2/42-tree.md → R6, R7). Kelta Next suite.
 * A level whose collection the user may not read is empty and the tree still renders; a field the
 * user may not read is never asked for (sparse fieldsets) and its value never shows.
 */
import { api, expect, isRecord, requireSlices, test } from '../../support/ui';
import { forSlice } from '../../support/slices';
import { dropTree, dropView, makeTree, node, recordReads, treeOf, treeView, viewPath, type TreeFixture, type TreeView } from '../../support/tree';

test.describe('P2.42 tree access', forSlice('p2/42'), () => {
  requireSlices();
  let fixture: TreeFixture | null = null;
  let view: TreeView | null = null;
  let hidden: string | null = null;
  test.afterEach(async ({ page }) => {
    if (hidden !== null) {
      const removed = await api(page.request, 'DELETE', `/api/profile-field-permissions/${hidden}`);
      expect([204, 404], 'owned field permission cleanup').toContain(removed.status);
    }
    await dropView(page.request, view);
    await dropTree(page.request, fixture);
    hidden = null;
    view = null;
    fixture = null;
  });

  test('unreadable level is empty; hidden field never requested', async ({ page, data }) => {
    // R6: no read grant on the documents collection.
    fixture = await makeTree(page.request, data, { readDocuments: false });
    expect((await api(page.request, 'GET', `/api/${fixture.documents.name}`)).status).toBe(403);
    // R7: the folders' status field is hidden from the user's own profile.
    const me = await api(page.request, 'GET', '/api/me');
    const relationships = isRecord(me.body.data) && isRecord(me.body.data.relationships) ? me.body.data.relationships : {};
    const profile = isRecord(relationships.profile) && isRecord(relationships.profile.data) ? String(relationships.profile.data.id) : '';
    expect(profile, 'the signed-in profile').not.toBe('');
    const made = await api(page.request, 'POST', '/api/profile-field-permissions', {
      data: {
        type: 'profile-field-permissions',
        attributes: { visibility: 'HIDDEN' },
        relationships: {
          profileId: { data: { type: 'profiles', id: profile } },
          fieldId: { data: { type: 'fields', id: fixture.fieldIds.state } },
        },
      },
    });
    expect(made.status, made.text.slice(0, 300)).toBe(201);
    hidden = String(isRecord(made.body.data) ? made.body.data.id : '');
    const folders = fixture.folders.name;
    await expect.poll(async () => {
      const schema = await api(page.request, 'GET', `/api/collection-definitions/${folders}`);
      return JSON.stringify(schema.body).includes('"state"');
    }, { message: 'the hidden field leaves the schema' }).toBe(false);

    view = await treeView(page.request, fixture, { persistKey: '' });
    const folderReads = recordReads(page, folders);
    await page.goto(viewPath(view));
    await expect(treeOf(page).getByRole('treeitem')).toHaveText([/Archive/, /Projects/]);
    await page.getByTestId(`library-tree-toggle-folder/${fixture.ids.Projects}`).click();
    await expect(node(page, 'Alpha')).toBeVisible();
    // The unreadable documents level is just empty: no error row, the folders still render.
    await expect(page.getByRole('alert')).toHaveCount(0);
    expect(folderReads.length).toBeGreaterThan(0);
    for (const request of folderReads) {
      const fields = new URL(request.url()).searchParams.get(`fields[${folders}]`);
      expect(fields, request.url()).not.toBeNull();
      expect(fields?.split(','), request.url()).not.toContain('state');
    }
  });
});
