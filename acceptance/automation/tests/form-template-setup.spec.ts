/**
 * Draft P6.17 R36–R38 — PDF form templates in setup (spec: kn-dev/specs/p6/17-form-documents.md).
 *
 * Kelta Next only. Browser cases through the shell's `/document-templates/new` and
 * `/form-templates/{id}`, signed in as tenant A's admin (support/browser.ts). `forSlice('p6/17')`
 * skips them until a stack lists the slice. Each case makes its own collection and template and
 * deletes both, the template first (a template's collection is a restrict reference). The preview's
 * sample record is found through search, so that case also needs the search index.
 */
import { expect, type APIRequestContext, type Page } from '@playwright/test';

import {
  admin,
  call,
  create,
  dropScratch,
  isRecord,
  resourceOf,
  resourcesOf,
  scratchCollection,
  show,
  uniqueName,
  type Resource,
  type Scratch,
} from '../support/api';
import { me, postRecord } from '../support/approvals';
import { signIn, test, uiPath } from '../support/browser';
import { deleted, isPngDataUri, templateKey } from '../support/documents';
import { FORM_PREVIEWS, FORM_TEMPLATES, formPdf } from '../support/forms';
import { forSlice } from '../support/slices';

/** A collection whose records name who signs. */
const membership = (request: APIRequestContext): Promise<Scratch> =>
  scratchCollection(request, admin, [
    { name: 'title', type: 'STRING', searchable: true },
    { name: 'ssn', type: 'STRING', encrypted: true, classification: 'pii' },
    { name: 'signer', type: 'LOOKUP', referenceTarget: 'users' },
  ]);

/** Creates a form over `formPdf()` on the New page; its editor is open after. */
async function newForm(page: Page, scratch: Scratch, key: string, made: (id: string) => void): Promise<string> {
  await signIn(page);
  await page.goto(uiPath('/document-templates/new'));
  await expect(page.getByTestId('document-new-kind-document'), 'a document is the default').toBeChecked();
  await page.getByTestId('document-new-kind-form').check();
  await page.getByTestId('document-new-name').fill(key.replaceAll('-', ' '));
  await page.getByTestId('document-new-collection').selectOption(scratch.name);
  await page.getByTestId('form-new-pdf').setInputFiles({
    name: 'form.pdf',
    mimeType: 'application/pdf',
    buffer: Buffer.from(formPdf(), 'base64'),
  });
  const answered = page.waitForResponse(
    (reply) => reply.request().method() === 'POST' && new URL(reply.url()).pathname.endsWith(FORM_TEMPLATES),
  );
  await page.getByTestId('document-new-create').click();
  const created = await answered;
  expect(created.status(), await created.text()).toBe(201);
  const { id } = ((await created.json()) as { data: { id: string } }).data;
  made(id);
  await expect(page).toHaveURL(uiPath(`/form-templates/${id}`));
  await expect(page.getByTestId('form-editor')).toBeVisible();
  return id;
}

/** The first page's image in a preview's answer. */
function firstImage(answer: Resource): string {
  const { pages } = answer.attributes;
  const [first] = Array.isArray(pages) ? pages : [];
  const image = isRecord(first) ? first.image : undefined;
  expect(isPngDataUri(image), 'the answer has a page image').toBe(true);
  return String(image);
}

test.describe('P6.17 PDF form templates in setup', forSlice('p6/17'), () => {
  test('setup › a new PDF form opens in its editor', async ({ page, request }) => {
    test.setTimeout(180_000);
    let scratch: Scratch | null = null;
    let id: string | null = null;
    try {
      scratch = await membership(request);
      const key = templateKey('acc-form');
      await newForm(page, scratch, key, (made) => {
        id = made;
      });
      // The page as core draws it, a box for the mapped field, and the PDF's other two to add.
      await expect(page.getByTestId('form-editor-page-image')).toBeVisible();
      await expect(page.getByTestId('form-editor-field').filter({ hasText: 'name' })).toHaveCount(1);
      await expect(page.getByTestId('form-editor-unmapped-field')).toHaveCount(2);

      const read = await call(request, admin, 'GET', `${FORM_TEMPLATES}/${id}`);
      expect(read.status, show(read)).toBe(200);
      expect(resourceOf(read).attributes).toMatchObject({
        key,
        label: key.replaceAll('-', ' '),
        collection: scratch.name,
        active: false,
        signer: 'signer',
        fields: [{ name: 'name', type: 'text', pdfField: 'name' }],
      });
    } finally {
      if (id !== null) await deleted(request, admin, `${FORM_TEMPLATES}/${id}`);
      await dropScratch(request, admin, scratch);
    }
  });

  test('setup › a preview hides protected values', async ({ page, request }) => {
    test.setTimeout(240_000);
    // Two values of one length: drawn as bullets, the two records' pages are the same.
    const [shown, other] = ['517-38-2946', '862-04-7153'];
    let scratch: Scratch | null = null;
    let id: string | null = null;
    try {
      scratch = await membership(request);
      const signer = { signer: { data: { type: 'users', id: (await me(request, admin)).id } } };
      const word = uniqueName('sample').replace('_', '');
      const record = await postRecord(request, admin, scratch, { title: word, ssn: shown }, signer);
      const twin = await postRecord(request, admin, scratch, { title: `${word} twin`, ssn: other }, signer);
      const stored = await call(request, admin, 'GET', `/api/${scratch.name}/${record.id}`);
      expect(resourceOf(stored).attributes.ssn, 'the admin may read the value itself').toBe(shown);
      await expect
        .poll(
          async () => {
            const found = await call(request, admin, 'GET', `/api/_search?filter[text]=${encodeURIComponent(word)}`);
            return found.status === 200 && resourcesOf(found).some((hit) => hit.id === record.id);
          },
          { timeout: 60_000, message: 'the sample record is indexed' },
        )
        .toBe(true);

      await newForm(page, scratch, templateKey('acc-form'), (made) => {
        id = made;
      });
      await page.getByTestId('form-editor-unmapped-field').filter({ hasText: 'ssn' }).click();
      await page.getByTestId('form-editor-prefill').selectOption('ssn');
      await page.getByTestId('form-editor-sample-search').fill(word);
      await page.getByTestId('form-editor-sample').selectOption(record.id);
      const answered = page.waitForResponse(
        (reply) => reply.request().method() === 'POST' && new URL(reply.url()).pathname.endsWith(FORM_PREVIEWS),
      );
      await page.getByTestId('form-editor-preview-run').click();
      const reply = await answered;
      const body = await reply.text();
      expect(reply.status(), body.slice(0, 2000)).toBe(201);
      expect(body, 'the answer does not name the value').not.toContain(shown);
      const drawn = firstImage((JSON.parse(body) as { data: Resource }).data);

      await expect(page.getByTestId('form-editor-preview-page')).toBeVisible();
      expect(await page.content(), 'the value is nowhere in the page').not.toContain(shown);

      // The image cannot be read as text, so the other record's page must be the same image.
      const sent = (reply.request().postDataJSON() as { data: { attributes: Record<string, unknown> } }).data.attributes;
      expect(sent.record).toBe(record.id);
      expect(sent.definition).toMatchObject({ fields: [{ name: 'name' }, { name: 'ssn', prefill: 'ssn' }] });
      const again = await create(request, admin, FORM_PREVIEWS, 'form-template-previews', { ...sent, record: twin.id });
      expect(again.status, show(again)).toBe(201);
      expect(firstImage(resourceOf(again)) === drawn, 'another value of the same length draws the same page').toBe(true);
    } finally {
      if (id !== null) await deleted(request, admin, `${FORM_TEMPLATES}/${id}`);
      await dropScratch(request, admin, scratch);
    }
  });
});

test.describe('P6.18 forms designed as a layout in setup', forSlice('p8/45'), () => {
  test('setup › a form designed from scratch opens in its editor', async ({ page, request }) => {
    test.setTimeout(180_000);
    let scratch: Scratch | null = null;
    let id: string | null = null;
    try {
      scratch = await membership(request);
      const key = templateKey('acc-form');
      await signIn(page);
      await page.goto(uiPath('/document-templates/new'));
      await page.getByTestId('document-new-kind-layout').check();
      await expect(page.getByTestId('form-new-pdf'), 'no PDF is asked for').toHaveCount(0);
      await page.getByTestId('document-new-name').fill(key.replaceAll('-', ' '));
      await page.getByTestId('document-new-collection').selectOption(scratch.name);
      const answered = page.waitForResponse(
        (reply) => reply.request().method() === 'POST' && new URL(reply.url()).pathname.endsWith(FORM_TEMPLATES),
      );
      await page.getByTestId('document-new-create').click();
      const created = await answered;
      expect(created.status(), await created.text()).toBe(201);
      id = ((await created.json()) as { data: { id: string } }).data.id;
      await expect(page).toHaveURL(uiPath(`/form-templates/${id}`));
      await expect(page.getByTestId('form-editor')).toBeVisible();
      await expect(page.getByTestId('document-editor-palette')).toBeVisible();

      const read = await call(request, admin, 'GET', `${FORM_TEMPLATES}/${id}`);
      expect(read.status, show(read)).toBe(200);
      const { layout, source, active } = resourceOf(read).attributes;
      expect([isRecord(layout), source ?? null, active]).toEqual([true, null, false]);
    } finally {
      if (id !== null) await deleted(request, admin, `${FORM_TEMPLATES}/${id}`);
      await dropScratch(request, admin, scratch);
    }
  });
});
