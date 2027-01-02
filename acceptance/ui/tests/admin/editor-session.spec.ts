/**
 * P8.45 — one edit session in Setup's editors (spec specs/p8/45-one-authoring-system.md R2, R3, R5, R7):
 * what a person typed can be undone, outlives a reload in this tab, is asked about before they leave and
 * is gone after they sign out; and two people who save the same item lose nothing.
 *
 * Kelta Next only. The document, form and mail template editors, as the tenant's admin: each case makes
 * its own template, and a PDF's or a form's its collection too, and deletes the template first (a template's
 * collection is a restrict reference). The first case signs in on its own, because it signs out.
 */
import type { APIRequestContext, Locator, Page } from '@playwright/test';
import { formPdf } from '../../../support/form-pdf';
import { forSlice } from '../../support/slices';
import {
  ADMIN,
  api,
  type DataFactory,
  expect,
  isRecord,
  requireSlices,
  SIGNED_OUT,
  signInThroughForm,
  signOut,
  SLUG,
  tenantPath,
  test,
  uniqueName,
} from '../../support/ui';

interface Editor {
  readonly name: string;
  /** Its config type, its route and the start of its test ids. */
  readonly type: 'document-templates' | 'form-templates' | 'message-templates';
  readonly testId: string;
  /** The attribute its settings title, and that control's label. */
  readonly title: readonly ['label', 'Label'] | readonly ['name', 'Name'];
  /** What a new template holds besides its key and its title. */
  readonly content: (data: DataFactory) => Promise<Record<string, unknown>>;
}

const ofCollection = async (data: DataFactory) => ({
  collection: (await data.titledCollection({ canRead: true })).name,
  active: false,
});

const EDITORS: readonly Editor[] = [
  {
    name: 'PDF template',
    type: 'document-templates',
    testId: 'document-editor',
    title: ['label', 'Label'],
    content: async (data) => ({ ...(await ofCollection(data)), body: [{ type: 'paragraph', content: [{ type: 'text', text: 'As first saved' }] }] }),
  },
  {
    name: 'form template',
    type: 'form-templates',
    testId: 'form-editor',
    title: ['label', 'Label'],
    content: async (data) => ({
      collection: (
        await data.defineCollection(
          {
            displayField: 'title',
            fields: [
              { name: 'title', displayName: 'Title', type: 'STRING', required: true },
              { name: 'signer', displayName: 'Signer', type: 'LOOKUP', referenceTarget: 'users' },
            ],
          },
          { recordAccess: { canRead: true } },
        )
      ).name,
      active: false,
      source: formPdf(),
      signer: 'signer',
      signature: { statement: 'I confirm this form.', place: { page: 1, x: 180, y: 320, width: 240, height: 24 } },
      fields: [{ name: 'fullName', label: 'Name', type: 'text', place: { page: 1, x: 180, y: 100, width: 240, height: 18 } }],
    }),
  },
  {
    name: 'mail template',
    type: 'message-templates',
    testId: 'mail-editor',
    title: ['name', 'Name'],
    content: async () => ({
      locale: 'en',
      subject: 'As first saved',
      body: { blocks: [{ type: 'paragraph', content: [{ type: 'text', text: 'As first saved' }] }] },
      variables: { type: 'object', properties: {}, additionalProperties: false },
    }),
  },
];

const FIRST = 'As first saved';

/** A template of its own collection; its path in the API. */
async function template(request: APIRequestContext, data: DataFactory, { type, title, content }: Editor): Promise<string> {
  // A mail's key has no hyphen, the others' no underscore.
  const key = uniqueName('acc').toLowerCase().replace(/[^a-z0-9]+/g, type === 'message-templates' ? '_' : '-');
  const made = await api(request, 'POST', `/api/${type}`, {
    data: { type, attributes: { key, [title[0]]: FIRST, ...(await content(data)) } },
  });
  expect(made.status, made.text.slice(0, 300)).toBe(201);
  return `/api/${type}/${isRecord(made.body.data) ? String(made.body.data.id) : ''}`;
}

const editorPath = (template: string): string => tenantPath(template.slice('/api'.length));

const attributesOf = async (request: APIRequestContext, path: string): Promise<Record<string, unknown>> => {
  const read = await api(request, 'GET', path);
  expect(read.status).toBe(200);
  return isRecord(read.body.data) && isRecord(read.body.data.attributes) ? read.body.data.attributes : {};
};

/** What somebody else saves meanwhile. */
async function otherSaves(request: APIRequestContext, path: string, attributes: Record<string, unknown>): Promise<void> {
  const [, , type, id] = path.split('/');
  const saved = await api(request, 'PATCH', path, { data: { type, id, attributes } });
  expect(saved.status, saved.text.slice(0, 300)).toBe(200);
}

/** The open editor's settings: a label and a description of the whole template. */
async function settings(page: Page, { testId, title }: Editor): Promise<{ readonly label: Locator; readonly description: Locator }> {
  await page.getByTestId(testId).getByRole('tab', { name: 'Settings', exact: true }).click();
  const panel = page.getByTestId(`${testId}-settings`);
  return { label: panel.getByLabel(title[1], { exact: true }), description: panel.getByLabel('Description', { exact: true }) };
}

/** The drafts this tab keeps for the workspace. */
const drafts = (page: Page): Promise<string[]> =>
  page.evaluate((prefix) => Object.keys(sessionStorage).filter((key) => key.startsWith(prefix)), `kelta_draft:${SLUG}:`);

test.describe('P8.45 one edit session', forSlice('p8/45'), () => {
  requireSlices();

  test.describe('one person', () => {
    test.use({ storageState: SIGNED_OUT });

    for (const editor of EDITORS) {
      test(`${editor.name}: undo, reload restores the draft, leaving asks, sign-out clears it`, async ({ page, data, request }) => {
        test.setTimeout(180_000);
        const path = await template(request, data, editor);
        // The browser's own question before a reload or a sign-out that leaves the page.
        page.on('dialog', (question) => void question.accept());
        try {
          await signInThroughForm(page, ADMIN);
          await page.goto(editorPath(path));
          let { label } = await settings(page, editor);
          await expect(label).toHaveValue(FIRST);

          await label.fill('Undone');
          await expect(page.getByTestId(`${editor.testId}-dirty`)).toBeVisible();
          await page.getByTestId('kn-edit-undo').click();
          await expect(label).toHaveValue(FIRST);
          await expect(page.getByTestId(`${editor.testId}-dirty`)).toHaveCount(0);
          await page.getByTestId('kn-edit-redo').click();
          await expect(label).toHaveValue('Undone');
          await label.fill('Kept in this tab');
          await expect.poll(() => drafts(page)).toHaveLength(1);

          await page.reload();
          await expect(page.getByTestId('kn-edit-draft')).toBeVisible();
          await page.getByTestId('kn-edit-draft-restore').click();
          ({ label } = await settings(page, editor));
          await expect(label).toHaveValue('Kept in this tab');

          const back = page.getByTestId(editor.testId).getByRole('button', { name: 'Back', exact: true });
          await back.click();
          await page.getByTestId('kn-unsaved').getByRole('button', { name: 'Keep editing' }).click();
          await expect(label).toHaveValue('Kept in this tab');
          await back.click();
          await page.getByTestId('kn-unsaved').getByRole('button', { name: 'Discard' }).click();
          await expect(page.getByTestId(editor.testId)).toHaveCount(0);
          await expect.poll(() => drafts(page), 'discarded work is not offered again').toHaveLength(0);

          await page.goto(editorPath(path));
          ({ label } = await settings(page, editor));
          await expect(label).toHaveValue(FIRST);
          await label.fill('Gone with the session');
          await expect.poll(() => drafts(page)).toHaveLength(1);
          await signOut(page);
          expect(await drafts(page)).toHaveLength(0);
          expect((await attributesOf(request, path))[editor.title[0]], 'nothing of it was saved').toBe(FIRST);
        } finally {
          expect((await api(request, 'DELETE', path)).status).toBe(204);
        }
      });
    }
  });

  for (const editor of EDITORS) {
    test(`${editor.name}: two people save: theirs is one undo away; mine keeps their other changes`, async ({ page, data, request }) => {
      test.setTimeout(120_000);
      const path = await template(request, data, editor);
      const save = page.getByTestId(`${editor.testId}-save`);
      const conflict = page.getByTestId('kn-edit-conflict');
      try {
        await page.goto(editorPath(path));
        const { label, description } = await settings(page, editor);
        await label.fill('Mine');
        await otherSaves(request, path, { [editor.title[0]]: 'Theirs', description: 'Theirs too' });
        await save.click();
        await expect(conflict).toBeVisible();
        await conflict.getByTestId('kn-edit-conflict-theirs').click();
        await expect(label).toHaveValue('Theirs');
        await expect(description).toHaveValue('Theirs too');
        await page.getByTestId('kn-edit-undo').click();
        await expect(label).toHaveValue('Mine');

        await otherSaves(request, path, { description: 'Theirs again' });
        await save.click();
        await expect(conflict).toBeVisible();
        await conflict.getByTestId('kn-edit-conflict-mine').click();
        await expect(conflict).toHaveCount(0);
        await expect(page.getByTestId(`${editor.testId}-dirty`)).toHaveCount(0);
        expect(await attributesOf(request, path)).toMatchObject({ [editor.title[0]]: 'Mine', description: 'Theirs again' });
      } finally {
        expect((await api(request, 'DELETE', path)).status).toBe(204);
      }
    });
  }
});
