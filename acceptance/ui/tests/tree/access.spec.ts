/**
 * P2.42 — the tree reads as the user (kn-dev spec specs/p2/42-tree.md → R6, R7). Kelta Next suite.
 * A level whose collection the user may not read is empty and the tree still renders; a field the
 * user may not read is never asked for (sparse fieldsets) and its value never shows.
 */
import type { Browser } from '@playwright/test';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type FixtureCall } from '../../../support/owned-record-access';
import { api, eventually, expect, isRecord, MEMBER, memberToken, newCapturedContext, requireSlices, STORAGE, test, UI_BASE_URL, WAITS } from '../../support/ui';
import { forSlice } from '../../support/slices';
import { dropTree, dropView, makeTree, node, recordReads, treeOf, treeView, viewPath, type TreeFixture, type TreeView } from '../../support/tree';

// The tree reads as the member: the admin holds VIEW_ALL_DATA, so no grant can hide a level from it.
test.describe('P2.42 tree access', forSlice('p2/42'), () => {
  requireSlices();
  let fixture: TreeFixture | null = null;
  let view: TreeView | null = null;
  let hidden: string | null = null;
  let granted: string | null = null;
  let member: Awaited<ReturnType<Browser['newContext']>> | null = null;
  test.afterEach(async ({ page }) => {
    await member?.close();
    if (hidden !== null) {
      const removed = await api(page.request, 'DELETE', `/api/profile-field-permissions/${hidden}`);
      expect([204, 404], 'owned field permission cleanup').toContain(removed.status);
    }
    if (granted !== null) {
      await releaseOwnedRecordAccess((method, path, body) => api(page.request, method, path, body), eventually, granted);
    }
    await dropView(page.request, view);
    await dropTree(page.request, fixture);
    hidden = null;
    granted = null;
    member = null;
    view = null;
    fixture = null;
  });

  test('unreadable level is empty; hidden field never requested', async ({ page, browser, data }) => {
    test.skip(MEMBER === null, WAITS.member);
    const asMember = { Authorization: `Bearer ${memberToken()}` };
    const memberCall: FixtureCall = (method, path, body) => api(page.request, method, path, body, asMember);
    // R6: the member may read the folders but holds no grant on the documents collection.
    fixture = await makeTree(page.request, data, { readDocuments: false });
    const folders = fixture.folders.name;
    granted = (await grantOwnedRecordAccess(
      (method, path, body) => api(page.request, method, path, body), eventually, true,
      { id: fixture.folders.id, name: folders }, { canRead: true }, memberCall,
    )) ?? null;
    await eventually('the member reads the folders', async () => (await memberCall('GET', `/api/${folders}`)).status === 200);
    expect((await memberCall('GET', `/api/${fixture.documents.name}`)).status).toBe(403);
    // R7: the folders' status field is hidden from the member's profile.
    const me = await api(page.request, 'GET', '/api/me', undefined, asMember);
    const relationships = isRecord(me.body.data) && isRecord(me.body.data.relationships) ? me.body.data.relationships : {};
    const profile = isRecord(relationships.profile) && isRecord(relationships.profile.data) ? String(relationships.profile.data.id) : '';
    expect(profile, 'the member profile').not.toBe('');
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
    await expect.poll(async () => {
      const schema = await memberCall('GET', `/api/collection-definitions/${folders}`);
      return JSON.stringify(schema.body).includes('"state"');
    }, { message: 'the hidden field leaves the schema' }).toBe(false);

    view = await treeView(page.request, fixture, { persistKey: '' });
    member = await newCapturedContext(browser, { baseURL: UI_BASE_URL, storageState: STORAGE.member });
    const memberPage = await member.newPage();
    const folderReads = recordReads(memberPage, folders);
    await memberPage.goto(viewPath(view));
    await expect(treeOf(memberPage).getByRole('treeitem')).toHaveText([/Archive/, /Projects/]);
    await memberPage.getByTestId(`view-node-library-tree-toggle-folder/${fixture.ids.Projects}`).click();
    await expect(node(memberPage, 'Alpha')).toBeVisible();
    // The unreadable documents level is just empty: no error row, the folders still render.
    await expect(memberPage.getByRole('alert')).toHaveCount(0);
    expect(folderReads.length).toBeGreaterThan(0);
    for (const request of folderReads) {
      const fields = new URL(request.url()).searchParams.get(`fields[${folders}]`);
      expect(fields, request.url()).not.toBeNull();
      expect(fields?.split(','), request.url()).not.toContain('state');
    }
  });
});
