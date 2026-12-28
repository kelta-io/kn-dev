/**
 * Draft P6.17 R36, the document half — the New page of document templates
 * (spec: kn-dev/specs/p6/17-form-documents.md; the page belongs to slice p6/12, C32).
 *
 * Kelta Next only. A browser case through the shell's `/document-templates/new`, signed in as tenant
 * A's admin (support/browser.ts). `forSlice('p6/12')` skips it until a stack lists the slice. It
 * makes its own collection and template and deletes both, the template first (a template's
 * collection is a restrict reference).
 */
import { expect } from '@playwright/test';

import { admin, call, dropScratch, resourceOf, scratchCollection, show, uniqueName, type Scratch } from '../support/api';
import { signIn, test, uiPath } from '../support/browser';
import { TEMPLATES, deleted } from '../support/documents';
import { forSlice } from '../support/slices';

test.describe('P6.12 document templates in setup', forSlice('p6/12'), () => {
  test('setup › a new document template opens in its editor', async ({ page, request }) => {
    test.setTimeout(180_000);
    let scratch: Scratch | null = null;
    let id: string | null = null;
    try {
      scratch = await scratchCollection(request, admin, [{ name: 'title', type: 'STRING' }]);
      const key = uniqueName('acc').toLowerCase().replace(/[^a-z0-9]+/g, '-');
      const name = key.replaceAll('-', ' ');
      await signIn(page);
      await page.goto(uiPath('/document-templates/new'));
      await page.getByTestId('document-new-name').fill(name);
      await page.getByTestId('document-new-collection').selectOption(scratch.name);
      await expect(page.getByTestId('document-new-key'), 'the key follows the name').toHaveValue(key);
      const answered = page.waitForResponse(
        (reply) => reply.request().method() === 'POST' && new URL(reply.url()).pathname.endsWith(TEMPLATES),
      );
      await page.getByTestId('document-new-create').click();
      const created = await answered;
      expect(created.status(), await created.text()).toBe(201);
      id = ((await created.json()) as { data: { id: string } }).data.id;

      await expect(page).toHaveURL(uiPath(`/document-templates/${id}`));
      await expect(page.getByTestId('document-editor')).toBeVisible();
      await expect(page.getByTestId('document-editor-canvas')).toContainText(name);
      const read = await call(request, admin, 'GET', `${TEMPLATES}/${id}`);
      expect(read.status, show(read)).toBe(200);
      expect(resourceOf(read).attributes).toMatchObject({
        key,
        label: name,
        collection: scratch.name,
        active: false,
        body: [{ type: 'paragraph', content: [{ type: 'text', text: name }] }],
      });
    } finally {
      if (id !== null) await deleted(request, admin, `${TEMPLATES}/${id}`);
      await dropScratch(request, admin, scratch);
    }
  });
});
