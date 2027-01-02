/**
 * P6.17 — Form documents: a mapped PDF form filled, reviewed and signed through the public API
 * (spec: kn-dev/specs/p6/17-form-documents.md, §6 Black-box).
 *
 * Kelta Next only. The administrator maps a small made-up PDF (`support/forms.ts`) and starts forms;
 * the member is the person who fills and signs them, so every case needs MEMBER_TOKEN, a signed-in
 * session. The template names three scratch collections: people (a customer field, an encrypted
 * number, the user who signs), and elections, which a signature writes.
 * What needs a delegated, an impersonated or a connected app's credential is in kn-core's
 * `authz_it::form_documents`, and a revoked key in its `protection::it`: no fixture here can make one
 * without disturbing other suites.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import {
  admin,
  call,
  create,
  errorsOf,
  expectError,
  isRecord,
  member,
  need,
  platformAdmin,
  resourceOf,
  resourcesOf,
  scratchCollection,
  show,
  uniqueName,
  until,
  update,
  type ApiResult,
  type Client,
  type Resource,
  type Scratch,
} from '../support/api';
import { emailOf, grantMember, me, patchRecord, postRecord } from '../support/approvals';
import {
  JSON_API,
  PDF,
  PNG_1X1,
  addField,
  deleted,
  documentIds,
  fieldId,
  hideField,
  raw,
  snapshotTenantSetting,
  templateKey,
  unhideField,
  writeProtectedTenantSetting,
} from '../support/documents';
import { createFlow, deleteFlow, finishedRun, launched, outputOf } from '../support/flows';
import {
  FORM_DOCUMENTS,
  FORM_INSPECTIONS,
  FORM_PREVIEWS,
  FORM_REVIEWS,
  FORM_TEMPLATES,
  at,
  exactRow,
  formPdf,
  oneColumn,
  words,
} from '../support/forms';
import { forSlice } from '../support/slices';
import { storedId } from '../../support/wire';

const NUMBER = '912-44-7718';
const MEMBER_PROFILE = 'Standard User';
/** Another PNG than `PNG_1X1`: one grey pixel. */
const PNG_OTHER = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR42mNoAAAAggCB2kUIOwAAAABJRU5ErkJggg==';
const STATEMENT = 'I declare that every answer above is true.';

type Item = Record<string, unknown>;

test.describe.configure({ mode: 'serial' });

// The layouts are p8/45's (spec p6/18 part B) and not a case of the Phase 6 gate, so each group names its slice.
test.describe('P6.17 form documents', () => {
  test.beforeEach(() => {
    test.setTimeout(180_000);
  });

  let people: Scratch | null = null;
  let elections: Scratch | null = null;
  let adminEmail = '';
  let signerId = '';
  let base: Resource;
  const templates: string[] = [];

  const collectionOf = (scratch: Scratch | null): Scratch => {
    if (scratch === null) throw new Error('the collection was not created');
    return scratch;
  };
  const signer = (): Client => need(member, 'MEMBER_TOKEN is not set');

  /** The form most cases use: a title, the protected number, a status, a second job and a tick. */
  function item(extra: Item = {}): Item {
    return {
      key: templateKey('acc-form'),
      label: 'Acceptance election',
      collection: collectionOf(people).name,
      active: true,
      source: formPdf(),
      signer: 'user',
      fields: [
        { name: 'fullName', label: 'Name', type: 'text', prefill: 'title', required: true, place: at(100) },
        {
          name: 'taxNumber', label: 'Number', type: 'text', prefill: 'taxNumber', required: true, hintLength: 4,
          maxLength: 11, pattern: '[0-9]{3}-[0-9]{2}-[0-9]{4}', place: at(140),
        },
        {
          name: 'status', label: 'Status', type: 'choice', required: true,
          options: [
            { value: 'single', label: 'Single', place: { page: 1, x: 180, y: 200, width: 12, height: 12 } },
            { value: 'joint', label: 'Joint', place: { page: 1, x: 240, y: 200, width: 12, height: 12 } },
          ],
        },
        { name: 'extra', label: 'Extra', type: 'number', min: '0', place: at(230) },
        { name: 'exempt', label: 'Exempt', type: 'checkbox', place: { page: 1, x: 180, y: 260, width: 12, height: 12 } },
      ],
      rules: [{
        name: 'exempt-alone', field: 'exempt', message: 'An exempt person claims no extra amount.',
        when: { all: [{ path: 'exempt', op: 'eq', value: true }, { path: 'extra', op: 'isNotNull' }] },
      }],
      signature: { statement: STATEMENT, place: at(320), datePlace: at(350) },
      runAs: adminEmail,
      writes: [{
        collection: collectionOf(elections).name,
        set: {
          title: { value: 'Election' }, person: { path: 'id' }, status: { answer: 'status' },
          taxNumber: { answer: 'taxNumber' }, form: { formDocument: true }, signedAt: { signedAt: true },
        },
      }],
      ...extra,
    };
  }

  /** The same form, designed: no uploaded PDF and no place (spec p6/18, part B). */
  function designed(extra: Item = {}): Item {
    const { source: _, ...rest } = item();
    const bare = (rest.fields as Item[]).map(({ place: _place, options, ...field }) => ({
      ...field,
      ...(options === undefined ? {} : { options: (options as Item[]).map(({ place: _box, ...option }) => option) }),
    }));
    return { ...rest, fields: bare, signature: { statement: STATEMENT }, layout: { body: layoutBody() }, ...extra };
  }

  /** Every field's box, both options' marks, the statement and the signature. */
  const layoutBody = (...more: Item[]): Item[] => [
    { type: 'heading', level: 1, content: [{ type: 'text', text: 'Acceptance election' }] },
    { type: 'answer', field: 'fullName', height: 7, border: 'box' },
    { type: 'answer', field: 'taxNumber', height: 7, border: 'comb' },
    words({ type: 'answerMark', field: 'status', option: 'single' }, ' Single ', { type: 'answerMark', field: 'status', option: 'joint' }, ' Joint'),
    { type: 'answer', field: 'extra', height: 7, border: 'box' },
    words({ type: 'answerMark', field: 'exempt' }, ' Exempt'),
    words({ type: 'statement' }),
    { type: 'signature', height: 14 },
    { type: 'signedOn', height: 6 },
    ...more,
  ];

  const preview = (request: APIRequestContext, attributes: Item): Promise<ApiResult> =>
    create(request, admin, FORM_PREVIEWS, 'form-template-previews', attributes);

  const firstPage = (result: ApiResult): string => String((resourceOf(result).attributes.pages as Item[])[0].image);

  const post = (request: APIRequestContext, attributes: Item): Promise<ApiResult> =>
    create(request, admin, FORM_TEMPLATES, 'form-templates', attributes);

  async function template(request: APIRequestContext, extra: Item = {}): Promise<Resource> {
    const created = await post(request, item(extra));
    expect(created.status, show(created)).toBe(201);
    templates.push(resourceOf(created).id);
    return resourceOf(created);
  }

  const keyOf = (resource: Resource): string => String(resource.attributes.key);

  async function person(request: APIRequestContext, attributes: Item = {}, user: string | null = signerId): Promise<Resource> {
    return postRecord(request, admin, collectionOf(people), { title: 'Ada Example', taxNumber: NUMBER, ...attributes },
      { user: { data: user === null ? null : { type: 'users', id: user } } });
  }

  function start(request: APIRequestContext, key: string, record: string, as: Client = admin): Promise<ApiResult> {
    return create(request, as, FORM_DOCUMENTS, 'form-documents', { template: key, collection: collectionOf(people).name, record });
  }

  /** A started form of a new person: `[form id, record]`. */
  async function started(request: APIRequestContext, on: Resource = base, attributes: Item = {}): Promise<[string, Resource]> {
    const record = await person(request, attributes);
    const answer = await start(request, keyOf(on), record.id);
    expect(answer.status, show(answer)).toBe(201);
    expect(resourceOf(answer).attributes).toMatchObject({ status: 'draft', record: record.id });
    return [resourceOf(answer).id, record];
  }

  const read = (request: APIRequestContext, form: string, as: Client = signer()): Promise<ApiResult> =>
    call(request, as, 'GET', `${FORM_DOCUMENTS}/${form}`);

  /** `PATCH`es the answers at the form's current `ETag`. */
  async function answer(request: APIRequestContext, form: string, answers: Item, as: Client = signer()): Promise<ApiResult> {
    const current = await read(request, form, as);
    const done = await raw(request, as, 'PATCH', `${FORM_DOCUMENTS}/${form}`, {
      Accept: JSON_API, 'If-Match': current.headers.etag ?? '*',
    }, { data: { type: 'form-documents', id: form, attributes: { answers } } });
    return { status: done.status, headers: done.headers, body: JSON.parse(done.bytes.toString('utf8')) as Item };
  }

  const review = (request: APIRequestContext, form: string, as: Client = signer()): Promise<ApiResult> =>
    call(request, as, 'POST', FORM_REVIEWS, {
      data: { type: 'form-reviews', relationships: { formDocument: { data: { type: 'form-documents', id: form } } } },
    });

  async function reviewed(request: APIRequestContext, form: string, answers: Item = { status: 'single' }): Promise<Resource> {
    const saved = await answer(request, form, answers);
    expect(saved.status, show(saved)).toBe(200);
    const made = await review(request, form);
    expect(made.status, show(made)).toBe(201);
    return resourceOf(made);
  }

  function sign(request: APIRequestContext, on: Resource, extra: Item = {}, as: Client = signer()): Promise<ApiResult> {
    const { challenge, contentDigest } = on.attributes;
    return create(request, as, `${FORM_REVIEWS}/${on.id}/signature`, 'form-signatures', {
      challenge, contentDigest, statementAccepted: true, name: 'Ada Example', method: 'typed', ...extra,
    });
  }

  /** A signed form: its id, its record and its document's id. */
  async function signed(request: APIRequestContext, on: Resource = base, extra: Item = {}): Promise<{ form: string; record: Resource; document: string }> {
    const [form, record] = await started(request, on);
    const done = await sign(request, await reviewed(request, form), extra);
    expect(done.status, show(done)).toBe(201);
    const [document] = await documentIds(request, admin, collectionOf(people), record.id);
    expect(document, 'the signed form is listed on the record').toBeDefined();
    return { form, record, document };
  }

  const valuesOf = (result: ApiResult): Record<string, Item> => resourceOf(result).attributes.values as Record<string, Item>;

  /** The records the signatures of `record`'s forms wrote. */
  async function written(request: APIRequestContext, record: string): Promise<Resource[]> {
    const listed = await call(request, admin, 'GET', `/api/${collectionOf(elections).name}?filter[person][eq]=${record}`);
    expect(listed.status, show(listed)).toBe(200);
    return resourcesOf(listed);
  }

  /** Core's own reading of a PDF: its page count, its form fields and its first page's image. */
  async function inspected(request: APIRequestContext, pdf: Buffer): Promise<{ pages: number; fields: unknown[]; image: string }> {
    const found = await create(request, admin, FORM_INSPECTIONS, 'form-template-inspections', { source: pdf.toString('base64') });
    expect(found.status, show(found)).toBe(201);
    const { pageCount, fields, pages } = resourceOf(found).attributes;
    const [first] = pages as Item[];
    return { pages: Number(pageCount), fields: fields as unknown[], image: String(first.image) };
  }

  async function file(request: APIRequestContext, path: string, as: Client = signer()): Promise<Buffer> {
    const answered = await raw(request, as, 'GET', path, { Accept: PDF });
    expect(answered.status, answered.bytes.toString('utf8').slice(0, 300)).toBe(200);
    expect(answered.headers['content-type']).toContain(PDF);
    expect(answered.headers['cache-control']).toContain('no-store');
    return answered.bytes;
  }

  test.beforeAll(async ({ request }) => {
    test.setTimeout(240_000);
    if (member === null) return;
    adminEmail = await emailOf(request, admin);
    signerId = (await me(request, member)).id;
    people = await scratchCollection(request, admin, [
      { name: 'title', type: 'STRING' },
      { name: 'taxNumber', type: 'STRING', encrypted: true },
      { name: 'user', type: 'LOOKUP', referenceTarget: 'users' },
    ]);
    elections = await scratchCollection(request, admin, [
      { name: 'title', type: 'STRING' },
      { name: 'status', type: 'STRING' },
      { name: 'taxNumber', type: 'STRING', encrypted: true },
      { name: 'plainNumber', type: 'STRING' },
      { name: 'form', type: 'STRING' },
      { name: 'signedAt', type: 'DATETIME' },
      { name: 'person', type: 'LOOKUP', referenceTarget: people.name },
    ]);
    for (const scratch of [people, elections]) {
      const open = await update(request, admin, `/api/collections/${scratch.id}`, 'collections', scratch.id, { flowAccess: 'write' });
      expect(open.status, show(open)).toBe(200);
    }
    await grantMember(request, people, {});
    base = await template(request);
  });

  test.afterAll(async ({ request }) => {
    test.setTimeout(180_000);
    for (const id of templates.splice(0)) await deleted(request, admin, `${FORM_TEMPLATES}/${id}`);
    for (const scratch of [elections, people]) {
      if (scratch !== null) await deleted(request, admin, `/api/collections/${scratch.id}?confirmDestructive=true`);
    }
  });

  test.describe('templates', forSlice('p6/17'), () => {
    test('is a config item with versions', async ({ request }) => {
      signer();
      const made = await template(request);
      const changed = await update(request, admin, `${FORM_TEMPLATES}/${made.id}`, 'form-templates', made.id, { label: 'Second edition' });
      expect(changed.status, show(changed)).toBe(200);
      const history = await call(request, admin, 'GET', `${FORM_TEMPLATES}/${made.id}/_history`);
      expect(history.status, show(history)).toBe(200);
      expect(resourcesOf(history)).toHaveLength(2);
      const exported = await call(request, admin, 'GET', `/api/admin/config/types/form-templates/items?filter[key]=${keyOf(made)}`);
      expect(exported.status, show(exported)).toBe(200);
      expect(resourcesOf(exported), 'a config item').toHaveLength(1);
      const listed = await call(request, admin, 'GET', `${FORM_TEMPLATES}?filter[key][eq]=${keyOf(made)}`);
      expect(resourcesOf(listed)[0].attributes, 'a list leaves the file out').not.toHaveProperty('source');
    });

    test('refuses a file that is not a PDF, an encrypted one and one over the limits', async ({ request }) => {
      signer();
      const text = Buffer.from('this is not a PDF').toString('base64');
      expectError(await post(request, item({ source: text })), 400, 'formSourceUnreadable', '/data/attributes/source');
      // An /Encrypt entry is refused before anything of the file is read.
      const plain = Buffer.from(formPdf(), 'base64').toString('latin1');
      const locked = plain.replace(/trailer\s*<</, (all) => `${all}/Encrypt<</Filter/Standard/V 1/R 2/O(00000000000000000000000000000000)/U(00000000000000000000000000000000)/P -4>>`);
      expect(locked).not.toBe(plain);
      expectError(await post(request, item({ source: Buffer.from(locked, 'latin1').toString('base64') })), 400, 'formSourceUnreadable');
      const operator = need(platformAdmin, 'PLATFORM_TOKEN is not set');
      const back = await snapshotTenantSetting(request, operator, 'documents.forms.max-pages');
      try {
        await writeProtectedTenantSetting(request, operator, 'documents.forms.max-pages', 1);
        const refused = await until(() => post(request, item({ source: formPdf({ pages: 2 }) })), (r) => r.status === 400, 15_000);
        expect(expectError(refused, 400, 'formSourceTooLarge').meta).toMatchObject({ reason: 'pages', limit: 1 });
      } finally {
        await back();
      }
    });

    test('a secret field is refused and an encrypted one allowed', async ({ request }) => {
      signer();
      await addField(request, admin, collectionOf(people), { name: 'pin', type: 'STRING', classification: 'secret' });
      const fields = (prefill: string): Item => ({
        fields: [{ name: 'one', label: 'One', type: 'text', prefill, place: at(100) }], rules: [], writes: null, runAs: null,
      });
      const refused = expectError(await post(request, item(fields('pin'))), 400, 'documentFieldNotMergeable');
      expect(refused.source?.pointer).toBe('/data/attributes/fields/0/prefill');
      await template(request, fields('taxNumber'));
    });

    test('a sensitive field needs a guard', async ({ request }) => {
      signer();
      const open = { fields: [{ name: 'claim', label: 'Claim', type: 'text', sensitive: true, place: at(100) }], rules: [], writes: null, runAs: null };
      expectError(await post(request, item(open)), 400, 'formSensitiveUnguarded', '/data/attributes/fields/0/sensitive');
      await template(request, { ...open, readPermission: 'DELETE_DOCUMENTS' });
    });
  });

  test.describe('layouts', forSlice('p8/45'), () => {
    let drawn: Resource;

    const save = async (request: APIRequestContext, attributes: Item): Promise<Resource> => {
      const made = await post(request, attributes);
      expect(made.status, show(made)).toBe(201);
      templates.push(resourceOf(made).id);
      return resourceOf(made);
    };
    /** The refusal of a layout with `blocks` after every box. */
    const refused = async (request: APIRequestContext, ...blocks: Item[]): Promise<ReturnType<typeof errorsOf>> => {
      const answered = await post(request, designed({ layout: { body: layoutBody(...blocks) } }));
      expect(answered.status, show(answered)).toBe(400);
      return errorsOf(answered);
    };
    const IMAGES = '/api/document-assets';
    /** A preview for each record, one after the other: a person's newer preview ends their older one. */
    const previews = async (request: APIRequestContext, of: Item, ...records: Resource[]): Promise<ApiResult[]> => {
      const pages: ApiResult[] = [];
      for (const { id } of records) {
        const page = await preview(request, { ...of, record: id });
        expect(page.status, show(page)).toBe(201);
        pages.push(page);
      }
      return pages;
    };

    test.beforeAll(async ({ request }) => {
      if (member !== null) drawn = await save(request, designed());
    });

    test('exactly one of a PDF and a layout', async ({ request }) => {
      signer();
      expectError(await post(request, designed({ source: formPdf() })), 400, 'formSourceRequired');
      const { layout: _, ...neither } = designed();
      expectError(await post(request, neither), 400, 'formSourceRequired');
      const both = await update(request, admin, `${FORM_TEMPLATES}/${drawn.id}`, 'form-templates', drawn.id, { source: formPdf() });
      expectError(both, 400, 'formSourceRequired');
    });

    test('changing a template from a PDF to a layout leaves a started form as it was', async ({ request }) => {
      const on = await template(request);
      const [form] = await started(request, on);
      const before = await file(request, `${FORM_DOCUMENTS}/${form}/blank`);
      const { layout, fields, signature } = designed();
      const turned = await update(request, admin, `${FORM_TEMPLATES}/${on.id}`, 'form-templates', on.id, { source: null, layout, fields, signature });
      expect(turned.status, show(turned)).toBe(200);
      expect((await file(request, `${FORM_DOCUMENTS}/${form}/blank`)).equals(before)).toBe(true);
      const [next] = await started(request, on);
      expect((await file(request, `${FORM_DOCUMENTS}/${next}/blank`)).equals(before)).toBe(false);
    });

    test('a record value in the text is refused', async ({ request }) => {
      signer();
      const errors = await refused(request, words('I, ', { type: 'field', path: 'title' }, ', agree'));
      expect(errors[0].source?.pointer).toMatch(/^\/data\/attributes\/layout\/body\/9/);
    });

    test('an unplaced field is refused at the field', async ({ request }) => {
      signer();
      const body = layoutBody().filter((block) => block.field !== 'extra');
      const error = expectError(await post(request, designed({ layout: { body } })), 400, 'formLayoutInvalid', '/data/attributes/fields/3');
      expect(error.meta).toMatchObject({ reason: 'notPlaced' });
    });

    test('too many pages, an overflowing row and an unknown character are refused', async ({ request }) => {
      const operator = need(platformAdmin, 'PLATFORM_TOKEN is not set');
      signer();
      const row = await refused(request, oneColumn(exactRow(6, words('One line'), words('and another that does not fit'))));
      expect(row.map((e) => e.code)).toContain('formLayoutOverflow');
      expect(row.find((e) => e.code === 'formLayoutOverflow')?.source?.pointer).toMatch(/^\/data\/attributes\/layout\/body\/9\/rows\/0\/cells\/0/);
      const glyph = await refused(request, words('\u{1F9FE}'));
      expect(glyph.map((e) => e.code)).toEqual(['formLayoutGlyphs']);
      const back = await snapshotTenantSetting(request, operator, 'documents.forms.max-pages');
      try {
        await writeProtectedTenantSetting(request, operator, 'documents.forms.max-pages', 1);
        const long = designed({ layout: { body: layoutBody({ type: 'pageBreak' }, words('Page two')) } });
        const pages = await until(() => post(request, long), (r) => r.status === 400, 15_000);
        expect(expectError(pages, 400, 'formSourceTooLarge', '/data/attributes/layout').meta).toMatchObject({ reason: 'pages', limit: 1 });
      } finally {
        await back();
      }
    });

    test('a statement off the page is refused', async ({ request }) => {
      signer();
      const body = layoutBody().map((block) =>
        JSON.stringify(block).includes('"statement"')
          ? oneColumn({ height: { exact: 400 }, cells: [{ verticalAlign: 'bottom', blocks: [block] }] })
          : block,
      );
      const answered = await post(request, designed({ layout: { body } }));
      expect(answered.status, show(answered)).toBe(400);
      const off = errorsOf(answered).filter((e) => e.code === 'formLayoutOverflow');
      expect(off.some((e) => /\/layout\/body\/6\//.test(e.source?.pointer ?? '')), show(answered)).toBe(true);
    });

    test('overlapping answer boxes are refused', async ({ request }) => {
      signer();
      const body = layoutBody().filter((block) => block.type !== 'answer');
      const box = (field: string): Item => ({ type: 'answer', field, height: 20 });
      body.push(oneColumn(exactRow(8, box('fullName')), exactRow(8, box('taxNumber')), exactRow(22, box('extra'))));
      const answered = await post(request, designed({ layout: { body } }));
      expect(answered.status, show(answered)).toBe(400);
      const met = errorsOf(answered).filter((e) => e.code === 'formLayoutInvalid');
      expect(met.map((e) => e.meta?.reason), show(answered)).toContain('overlaps');
    });

    test('an encrypted prefill is a hint in the form and dots in the preview', async ({ request }) => {
      const [form] = await started(request, drawn);
      const shown = await read(request, form);
      expect(JSON.stringify(shown.body)).not.toContain(NUMBER);
      expect(valuesOf(shown).taxNumber).toMatchObject({ hint: NUMBER.slice(-4) });
      // Two numbers of one length draw one page: nothing of the value is in the image.
      const [one, two] = [await person(request), await person(request, { taxNumber: '111-22-3333' })];
      const pages = await previews(request, { template: keyOf(drawn) }, one, two);
      expect(firstPage(pages[0]) === firstPage(pages[1])).toBe(true);
      const other = await preview(request, { template: keyOf(drawn), record: (await person(request, { title: 'Bo' })).id });
      expect(firstPage(other) === firstPage(pages[0]), 'a plain value is drawn').toBe(false);
    });

    test('a form with a layout is prefilled, answered, reviewed, signed, written and downloaded', async ({ request }) => {
      const [form, record] = await started(request, drawn);
      expect(valuesOf(await read(request, form)).fullName).toMatchObject({ value: 'Ada Example' });
      const live = await reviewed(request, form, { status: 'joint', extra: '12.5' });
      const pdf = await file(request, `${FORM_REVIEWS}/${live.id}/file`);
      const done = await sign(request, live);
      expect(done.status, show(done)).toBe(201);
      const [row] = await written(request, record.id);
      expect(row.attributes).toMatchObject({ status: 'joint', taxNumber: NUMBER, form });
      const [document] = await documentIds(request, admin, collectionOf(people), record.id);
      const signedPdf = await file(request, `/api/documents/${document}/file`);
      const found = await inspected(request, signedPdf);
      expect(found.pages).toBe(1);
      expect((await inspected(request, pdf)).image === found.image, 'the signature is drawn').toBe(false);
    });

    test('the form definition is the same shape for both sources', async ({ request }) => {
      const shapes = await Promise.all([base, drawn].map(async (on) => {
        const [form] = await started(request, on);
        const answered = await call(request, signer(), 'GET', `${FORM_DOCUMENTS}/${form}?include=form`);
        expect(answered.status, show(answered)).toBe(200);
        const [definition] = (answered.body as { included: Resource[] }).included;
        expect(JSON.stringify(definition)).not.toContain('layout');
        const { fields, ...rest } = definition.attributes as { fields: Item[] } & Item;
        return { members: Object.keys(rest).sort(), fields: fields.map((field) => Object.keys(field).sort()) };
      }));
      expect(shapes[1]).toEqual(shapes[0]);
    });

    test("the New page's first layout saves as it is", async ({ request }) => {
      signer();
      const made = await save(request, {
        key: templateKey('acc-form'), label: 'New form', collection: collectionOf(people).name, signer: 'user', active: false,
        fields: [{ name: 'newField', label: 'New field', type: 'text' }],
        signature: { statement: STATEMENT },
        layout: {
          body: [
            { type: 'heading', level: 1, content: [{ type: 'text', text: 'New form' }] },
            words('New field'),
            { type: 'answer', field: 'newField', height: 7, border: 'box' },
            words({ type: 'statement' }),
            words('Signature'),
            { type: 'signature', height: 15 },
            words('Date of signing'),
            { type: 'signedOn', height: 7, width: 50 },
          ],
        },
      });
      expect(made.attributes).toMatchObject({ active: false });
    });

    test('a preview says when an image changed since the drawing', async ({ request }) => {
      signer();
      const key = templateKey('acc-logo');
      const image = await create(request, admin, IMAGES, 'document-assets', { key, label: 'Logo', mediaType: 'image/png', content: PNG_1X1 });
      expect(image.status, show(image)).toBe(201);
      const layout = { body: layoutBody({ type: 'image', asset: key, width: { mm: 20 } }) };
      const on = await save(request, designed({ layout }));
      try {
        const record = (await person(request)).id;
        const current = async (): Promise<unknown> => {
          const answered = await preview(request, { template: keyOf(on), record });
          expect(answered.status, show(answered)).toBe(201);
          return resourceOf(answered).attributes.drawingCurrent;
        };
        expect(await current()).toBe(true);
        expectError(await call(request, admin, 'DELETE', `${IMAGES}/${resourceOf(image).id}`), 409, 'IN_USE');
        const edited = await update(request, admin, `${IMAGES}/${resourceOf(image).id}`, 'document-assets', resourceOf(image).id, { content: PNG_OTHER });
        expect(edited.status, show(edited)).toBe(200);
        expect(await current()).toBe(false);
        const redrawn = await update(request, admin, `${FORM_TEMPLATES}/${on.id}`, 'form-templates', on.id, { layout: { ...layout, redraw: 1 } });
        expect(redrawn.status, show(redrawn)).toBe(200);
        expect(await current()).toBe(true);
      } finally {
        // The template keeps its image.
        await deleted(request, admin, `${FORM_TEMPLATES}/${templates.splice(templates.indexOf(on.id), 1)[0]}`);
        await deleted(request, admin, `${IMAGES}/${resourceOf(image).id}`);
      }
    });

    test('a preview of an unsaved layout stores nothing and hides protected values', async ({ request }) => {
      signer();
      const definition = designed();
      const [one, two] = [await person(request), await person(request, { taxNumber: '111-22-3333' })];
      const pages = await previews(request, { definition }, one, two);
      for (const page of pages) {
        expect(JSON.stringify(page.body)).not.toContain(NUMBER);
        expect(resourceOf(page).attributes).not.toHaveProperty('drawingCurrent');
      }
      expect(firstPage(pages[0]) === firstPage(pages[1])).toBe(true);
      const listed = await call(request, admin, 'GET', `${FORM_TEMPLATES}?filter[key][eq]=${String(definition.key)}`);
      expect(resourcesOf(listed)).toHaveLength(0);
      const broken = designed({ layout: { body: layoutBody().slice(0, -2) } });
      const problem = expectError(await preview(request, { definition: broken, record: one.id }), 400, 'formLayoutInvalid');
      expect(problem.source?.pointer).toBe('/data/attributes/definition/signature');
    });
  });

  test.describe('start', forSlice('p6/17'), () => {
    test('one open form per person and record', async ({ request }) => {
      const [form, record] = await started(request);
      const again = await start(request, keyOf(base), record.id);
      expect(expectError(again, 409, 'FORM_DOCUMENT_OPEN').meta).toMatchObject({ formDocument: form });
      const done = await sign(request, await reviewed(request, form));
      expect(done.status, show(done)).toBe(201);
      const next = await start(request, keyOf(base), record.id);
      expect(next.status, `a signed form blocks nothing: ${show(next)}`).toBe(201);
    });

    test('every unavailable template has one answer', async ({ request }) => {
      signer();
      const record = await person(request);
      const inactive = await template(request, { active: false });
      const early = await template(request, { availableFrom: '2999-01-01' });
      const late = await template(request, { availableUntil: '2001-01-01' });
      const answers = [];
      for (const key of ['acc-no-such-form', keyOf(inactive), keyOf(early), keyOf(late)]) {
        const refused = await start(request, key, record.id);
        const error = expectError(refused, 422, 'FORM_TEMPLATE_UNAVAILABLE');
        answers.push(JSON.stringify([error.detail, error.meta?.reason]));
      }
      expect(new Set(answers).size, 'the causes are not told apart').toBe(1);
      const guarded = await template(request, { permission: 'DELETE_DOCUMENTS' });
      const refused = await start(request, keyOf(guarded), record.id, signer());
      expectError(refused, 422, 'FORM_TEMPLATE_UNAVAILABLE');
    });

    test('the signer comes from the record', async ({ request }) => {
      const [form] = await started(request);
      const shown = resourceOf(await read(request, form));
      expect(shown.relationships?.signer).toMatchObject({ data: { type: 'users', id: signerId } });
      const mine = await call(request, signer(), 'GET', `${FORM_DOCUMENTS}?filter[signer]=me&page[size]=100`);
      expect(mine.status, show(mine)).toBe(200);
      expect(resourcesOf(mine).map((f) => f.id)).toContain(form);
    });

    test('an inactive or missing signer has one answer', async ({ request }) => {
      signer();
      const nobody = await person(request, {}, null);
      const missing = expectError(await start(request, keyOf(base), nobody.id), 422, 'FORM_SIGNER_UNAVAILABLE');
      const profile = resourceOf(await call(request, admin, 'GET', `/api/users/${signerId}?include=profileId`)).relationships?.profileId;
      const email = `${uniqueName('leaver')}@example.com`;
      const user = await create(request, admin, '/api/users', 'users', { email, firstName: 'Lee', lastName: 'Ver' }, { profileId: profile });
      expect(user.status, show(user)).toBe(201);
      const id = resourceOf(user).id;
      const gone = await update(request, admin, `/api/users/${id}`, 'users', id, { status: 'INACTIVE' });
      expect(gone.status, show(gone)).toBe(200);
      const left = await person(request, {}, id);
      const inactive = expectError(await start(request, keyOf(base), left.id), 422, 'FORM_SIGNER_UNAVAILABLE');
      expect(inactive.detail).toBe(missing.detail);
    });

    test('a changed signer stops the review and the signature', async ({ request }) => {
      const [form, record] = await started(request);
      const live = await reviewed(request, form);
      const moved = await update(request, admin, `/api/${collectionOf(people).name}/${record.id}`, collectionOf(people).name, record.id, {});
      expect(moved.status, show(moved)).toBe(200);
      const other = (await me(request, admin)).id;
      const relinked = await call(request, admin, 'PATCH', `/api/${collectionOf(people).name}/${record.id}`, {
        data: { type: collectionOf(people).name, id: record.id, relationships: { user: { data: { type: 'users', id: other } } } },
      });
      expect(relinked.status, show(relinked)).toBe(200);
      expectError(await sign(request, live), 409, 'FORM_SIGNER_CHANGED');
      expectError(await review(request, form), 409, 'FORM_SIGNER_CHANGED');
      expect(await written(request, record.id)).toHaveLength(0);
    });

    test('a locked field the signer cannot read is refused', async ({ request }) => {
      signer();
      const locked = await template(request, {
        fields: [{ name: 'fullName', label: 'Name', type: 'text', prefill: 'title', mode: 'locked', place: at(100) }],
        rules: [], writes: null, runAs: null,
      });
      const record = await person(request);
      const grant = await hideField(request, MEMBER_PROFILE, collectionOf(people), 'title');
      try {
        const refused = await until(() => start(request, keyOf(locked), record.id), (r) => r.status !== 201, 1);
        expect(expectError(refused, 422, 'FORM_SIGNER_CANNOT_READ').meta).toMatchObject({ field: 'fullName' });
      } finally {
        await unhideField(request, grant);
      }
    });

    test('a flow starts a form once', async ({ request }) => {
      signer();
      const record = await person(request);
      const step = (next: Item): Item => ({
        type: 'task', tool: 'form.start', parameters: { template: keyOf(base), 'record.$': '$.input.record' }, ...next,
      });
      const flow = await createFlow(request, admin, {
        definition: {
          startAt: 'First',
          states: { First: step({ resultPath: '$.first', next: 'Second' }), Second: step({ resultPath: '$.second', end: true }) },
        },
      });
      try {
        const run = await finishedRun(request, admin, await launched(request, admin, flow.id, { record: record.id }));
        expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
        const { first, second } = outputOf(run) as { first: Item; second: Item };
        expect(first).toMatchObject({ status: 'draft', signer: signerId, created: true });
        expect(second).toEqual({ ...first, created: false });
        expect((await read(request, String(first.id))).status).toBe(200);
      } finally {
        await deleteFlow(request, admin, flow.id);
      }
    });
  });

  test.describe('fill', forSlice('p6/17'), () => {
    test('an edited template leaves a started form as it was', async ({ request }) => {
      signer();
      const edited = await template(request);
      const [form] = await started(request, edited);
      const fields = [{ name: 'other', label: 'Other', type: 'text', place: at(100) }];
      const changed = await update(request, admin, `${FORM_TEMPLATES}/${edited.id}`, 'form-templates', edited.id,
        { label: 'Another form', fields, rules: [], writes: [], signature: { statement: 'Another statement.', place: at(320) } });
      expect(changed.status, show(changed)).toBe(200);
      const live = await reviewed(request, form);
      expect(live.attributes.statement).toBe(STATEMENT);
      const [later] = await started(request, edited);
      expect(Object.keys(valuesOf(await read(request, later)))).toEqual(['other']);
    });

    test('a deactivated template stops review and signature', async ({ request }) => {
      signer();
      const withdrawn = await template(request);
      const [form] = await started(request, withdrawn);
      const live = await reviewed(request, form);
      const off = await update(request, admin, `${FORM_TEMPLATES}/${withdrawn.id}`, 'form-templates', withdrawn.id, { active: false });
      expect(off.status, show(off)).toBe(200);
      expectError(await sign(request, live), 422, 'FORM_TEMPLATE_UNAVAILABLE');
      expectError(await review(request, form), 422, 'FORM_TEMPLATE_UNAVAILABLE');
    });

    test('a corrected record shows until answered', async ({ request }) => {
      const [form, record] = await started(request);
      expect(valuesOf(await read(request, form)).fullName).toMatchObject({ value: 'Ada Example' });
      const fix = async (title: string): Promise<void> => {
        const fixed = await patchRecord(request, admin, collectionOf(people), record.id, { title });
        expect(fixed.status, show(fixed)).toBe(200);
      };
      await fix('Ada Corrected');
      expect(valuesOf(await read(request, form)).fullName).toMatchObject({ value: 'Ada Corrected' });
      expect((await answer(request, form, { fullName: 'Ada Answered' })).status).toBe(200);
      await fix('Ada Again');
      expect(valuesOf(await read(request, form)).fullName).toMatchObject({ value: 'Ada Answered' });
    });

    test('null brings the prefill back, an empty string does not', async ({ request }) => {
      const [form] = await started(request);
      const blank = await answer(request, form, { fullName: '' });
      expect(blank.status, show(blank)).toBe(200);
      expect(valuesOf(await read(request, form)).fullName.value).toBe('');
      const back = await answer(request, form, { fullName: null });
      expect(back.status, show(back)).toBe(200);
      expect(valuesOf(await read(request, form)).fullName.value).toBe('Ada Example');
    });

    test('only the signer answers, and only at the current version', async ({ request }) => {
      const [form] = await started(request);
      const staff = await answer(request, form, { status: 'joint' }, admin);
      expect(staff.status, show(staff)).toBe(403);
      const patch = (headers: Record<string, string>) =>
        raw(request, signer(), 'PATCH', `${FORM_DOCUMENTS}/${form}`, { Accept: JSON_API, ...headers }, {
          data: { type: 'form-documents', id: form, attributes: { answers: { status: 'joint' } } },
        });
      expect((await patch({})).status, 'If-Match is required').toBe(428);
      const etag = (await read(request, form)).headers.etag;
      expect((await patch({ 'If-Match': etag })).status).toBe(200);
      expect((await patch({ 'If-Match': etag })).status, 'the older version').toBe(412);
      expectError(await answer(request, form, { nope: 1 }), 400, 'formAnswerNotAllowed');
      expectError(await answer(request, form, { status: 'widowed' }), 400, 'formAnswerInvalid');
      expectError(await answer(request, form, { extra: 'many' }), 400, 'formAnswerInvalid');
    });

    test('a protected value is only a hint', async ({ request }) => {
      const [form] = await started(request);
      const before = await read(request, form);
      expect(valuesOf(before).taxNumber).toMatchObject({ present: true, hint: NUMBER.slice(-4) });
      expect(JSON.stringify(before.body)).not.toContain(NUMBER);
      const changed = await answer(request, form, { taxNumber: '900-11-2233' });
      expect(changed.status, show(changed)).toBe(200);
      expect(JSON.stringify(changed.body)).not.toContain('900-11-2233');
      expect(valuesOf(changed).taxNumber).toMatchObject({ present: true, hint: '2233' });
    });
  });

  test.describe('review', forSlice('p6/17'), () => {
    test('every problem is answered together', async ({ request }) => {
      const [form] = await started(request);
      const saved = await answer(request, form, { fullName: '', exempt: true, extra: '3' });
      expect(saved.status, `a half-filled form saves: ${show(saved)}`).toBe(200);
      const refused = await review(request, form);
      expect(refused.status, show(refused)).toBe(422);
      const found = errorsOf(refused);
      expect(found.every((error) => error.code === 'FORM_INCOMPLETE')).toBe(true);
      expect(found.map((error) => [error.meta?.field, error.meta?.reason])).toEqual([
        ['fullName', 'required'], ['status', 'required'], ['exempt', 'rule'],
      ]);
      expect(found[2]).toMatchObject({ detail: 'An exempt person claims no extra amount.', meta: { rule: 'exempt-alone' } });
    });

    test('the PDF shows what will be signed', async ({ request }) => {
      const [form] = await started(request);
      const live = await reviewed(request, form);
      expect(live.attributes).toMatchObject({ statement: STATEMENT, pageCount: 1 });
      expect(String(live.attributes.contentDigest)).toMatch(/^[0-9a-f]{64}$/);
      const shown = await inspected(request, await file(request, `${FORM_REVIEWS}/${live.id}/file`));
      const blank = await inspected(request, await file(request, `${FORM_DOCUMENTS}/${form}/blank`));
      expect(shown.pages).toBe(1);
      expect(shown.image, 'the answers are on the page').not.toBe(blank.image);
      const staff = await raw(request, admin, 'GET', `${FORM_REVIEWS}/${live.id}/file`, { Accept: PDF });
      expect(staff.status, 'the protected values are the signer\'s').toBeGreaterThanOrEqual(403);
      const other = await reviewed(request, form, { status: 'joint' });
      expect(other.attributes.contentDigest).not.toBe(live.attributes.contentDigest);
    });

    test('a review expires', async ({ request }) => {
      signer();
      const operator = need(platformAdmin, 'PLATFORM_TOKEN is not set');
      const back = await snapshotTenantSetting(request, operator, 'documents.forms.review-ttl-seconds');
      try {
        await writeProtectedTenantSetting(request, operator, 'documents.forms.review-ttl-seconds', 60);
        const [form] = await started(request);
        const short = await until(
          () => reviewed(request, form),
          (made) => Date.parse(String(made.attributes.expiresAt)) - Date.now() < 90_000,
          15_000,
        );
        const left = Date.parse(String(short.attributes.expiresAt)) - Date.now();
        expect(left).toBeLessThan(90_000);
        await new Promise((resolve) => setTimeout(resolve, left + 1_500));
        expectError(await sign(request, short), 409, 'FORM_REVIEW_ENDED');
      } finally {
        await back();
      }
    });

    test('a second review ends the first', async ({ request }) => {
      const [form] = await started(request);
      const first = await reviewed(request, form);
      const second = await review(request, form);
      expect(second.status, show(second)).toBe(201);
      expectError(await sign(request, first), 409, 'FORM_REVIEW_ENDED');
      expect((await sign(request, resourceOf(second))).status).toBe(201);
    });
  });

  test.describe('sign', forSlice('p6/17'), () => {
    test('an answer after review ends the review', async ({ request }) => {
      const [form] = await started(request);
      const live = await reviewed(request, form);
      expect(resourceOf(await read(request, form)).attributes.status).toBe('in-review');
      expect((await answer(request, form, { status: 'joint' })).status).toBe(200);
      expect(resourceOf(await read(request, form)).attributes.status).toBe('draft');
      expectError(await sign(request, live), 409, 'FORM_REVIEW_ENDED');
      const done = await sign(request, await reviewed(request, form));
      expect(done.status, show(done)).toBe(201);
      expectError(await answer(request, form, { status: 'single' }), 409, 'FORM_DOCUMENT_SIGNED');
    });

    test('a PAT neither reviews nor signs', async ({ request }) => {
      const [form] = await started(request);
      const live = await reviewed(request, form);
      const made = await create(request, signer(), '/api/me/tokens', 'personal-access-tokens', {
        name: uniqueName('acc-form'), expiresAt: new Date(Date.now() + 3_600_000).toISOString(),
      });
      test.skip(made.status === 403, 'the member may hold no PAT on this stack');
      expect(made.status, `${made.status}`).toBe(201);
      const token = resourceOf(made);
      const pat: Client = { label: 'the signer\'s PAT', base: signer().base, token: String(token.attributes.token) };
      try {
        expect((await read(request, form, pat)).status, 'it reads the form').toBe(200);
        expectError(await review(request, form, pat), 403, 'SIGNATURE_NOT_ALLOWED');
        expectError(await sign(request, live, {}, pat), 403, 'SIGNATURE_NOT_ALLOWED');
      } finally {
        await deleted(request, signer(), `/api/me/tokens/${token.id}`);
      }
      expect((await sign(request, live)).status, 'the review is still live').toBe(201);
    });

    test('a used, wrong or foreign challenge has one answer', async ({ request }) => {
      const [form] = await started(request);
      const live = await reviewed(request, form);
      const wrong = Buffer.alloc(32, 7).toString('base64url');
      const details = [
        await sign(request, live, { challenge: wrong }),
        await sign(request, live, { contentDigest: '0'.repeat(64) }),
        await sign(request, live, {}, admin),
        await sign(request, { ...live, id: live.id.replace(/.$/, (c) => (c === '0' ? '1' : '0')) }),
      ].map((refused) => expectError(refused, 409, 'FORM_REVIEW_ENDED').detail);
      expect((await sign(request, live, { statementAccepted: false })).status).toBe(400);
      expect((await sign(request, live)).status).toBe(201);
      details.push(expectError(await sign(request, live, { challenge: wrong }), 409, 'FORM_REVIEW_ENDED').detail);
      expect(new Set(details).size, 'the causes are not told apart').toBe(1);
    });

    test('a repeated signature is replayed once', async ({ request }) => {
      const [form, record] = await started(request);
      const live = await reviewed(request, form);
      const [one, two] = await Promise.all([sign(request, live), sign(request, live)]);
      expect([one.status, two.status].sort(), `${show(one)} ${show(two)}`).toEqual([200, 201]);
      const again = await sign(request, live);
      expect(again.status, show(again)).toBe(200);
      expect(again.body.meta).toMatchObject({ replayed: true });
      expect(resourceOf(again).id).toBe(resourceOf(one).id);
      expect(await written(request, record.id)).toHaveLength(1);
      expect(await documentIds(request, admin, collectionOf(people), record.id)).toHaveLength(1);
    });

    test('the signed PDF has no form fields, scripts or links', async ({ request }) => {
      const layout = await post(request, designed());
      expect(layout.status, show(layout)).toBe(201);
      templates.push(resourceOf(layout).id);
      for (const on of [base, resourceOf(layout)]) {
        const { document } = await signed(request, on);
        const pdf = await file(request, `/api/documents/${document}/file`);
        const found = await inspected(request, pdf);
        expect(found.fields).toEqual([]);
        const plain = pdf.toString('latin1');
        for (const name of ['/AcroForm', '/JavaScript', '/OpenAction', '/Launch', '/EmbeddedFile', '/URI']) {
          expect(plain.includes(name), name).toBe(false);
        }
      }
      const [form] = await started(request);
      const drawn = await sign(request, await reviewed(request, form), { method: 'drawn', image: PNG_1X1 });
      expect(drawn.status, show(drawn)).toBe(201);
    });
  });

  test.describe('writes', forSlice('p6/17'), () => {
    test('the record and the PDF are stored together', async ({ request }) => {
      const { form, record } = await signed(request);
      const [row, ...rest] = await written(request, record.id);
      expect(rest).toHaveLength(0);
      expect(row.attributes).toMatchObject({ status: 'single', taxNumber: NUMBER, form });
      expect(Math.abs(Date.now() - Date.parse(String(row.attributes.signedAt)))).toBeLessThan(120_000);
      expect(await documentIds(request, admin, collectionOf(people), record.id)).toHaveLength(1);
    });

    test('a refused record leaves the form unsigned and names no cause', async ({ request }) => {
      signer();
      const rule = await create(request, admin, '/api/validation-rules', 'validation-rules',
        { name: 'no-joint', errorConditionFormula: 'status = "joint"', errorMessage: 'No joint elections.', active: true },
        { collectionId: { data: { type: 'collections', id: collectionOf(elections).id } } });
      expect(rule.status, show(rule)).toBe(201);
      try {
        const [form, record] = await started(request);
        const live = await reviewed(request, form, { status: 'joint' });
        const refused = await until(() => sign(request, live), () => true, 1);
        expectError(refused, 422, 'FORM_WRITE_REFUSED');
        expect(JSON.stringify(refused.body)).not.toMatch(/joint|validation|election/i);
        expect(await written(request, record.id)).toHaveLength(0);
        expect(await documentIds(request, admin, collectionOf(people), record.id)).toHaveLength(0);
        expect(resourceOf(await read(request, form)).attributes.status).toBe('in-review');
      } finally {
        await deleted(request, admin, `/api/validation-rules/${resourceOf(rule).id}`);
      }
    });

    test('the writing user is required and must exist', async ({ request }) => {
      signer();
      // That an admin cannot name a user with more rights is kn-core's
      // `authz_it::form_documents::run_as_is_covered`: no fixture here has a limited administrator.
      expectError(await post(request, item({ runAs: null })), 400, 'formRunAsRequired');
      const unknown = await post(request, item({ runAs: 'nobody@example.invalid' }));
      expect(unknown.status, show(unknown)).toBe(400);
    });

    test('a protected answer needs an encrypted field', async ({ request }) => {
      signer();
      const writes = [{
        collection: collectionOf(elections).name, set: { title: { value: 'Election' }, plainNumber: { answer: 'taxNumber' } },
      }];
      expectError(await post(request, item({ writes })), 400, 'formWriteUnprotected', '/data/attributes/writes/0/set/plainNumber');
    });

    test('an encrypted record path, or a formula over one, is refused', async ({ request }) => {
      signer();
      await addField(request, admin, collectionOf(people), {
        name: 'numberLabel', type: 'FORMULA', formula: { expression: 'taxNumber & "!"', returnType: 'STRING' },
      }).catch(() => undefined);
      const hasFormula = await fieldId(request, collectionOf(people), 'numberLabel').then(() => true, () => false);
      for (const path of hasFormula ? ['taxNumber', 'numberLabel'] : ['taxNumber']) {
        const writes = [{ collection: collectionOf(elections).name, set: { title: { value: 'x' }, status: { path } } }];
        const refused = await post(request, item({ writes }));
        expect(refused.status, show(refused)).toBe(400);
        expect(errorsOf(refused)[0].source?.pointer).toContain('/data/attributes/writes/0/set/status');
      }
    });
  });

  test.describe('read', forSlice('p6/17'), () => {
    test('the blank form has every page', async ({ request }) => {
      signer();
      const long = await template(request, { source: formPdf({ pages: 3 }) });
      const [form] = await started(request, long);
      const blank = await inspected(request, await file(request, `${FORM_DOCUMENTS}/${form}/blank`));
      expect(blank).toMatchObject({ pages: 3, fields: [] });
    });

    test("the signed form is in the record's documents", async ({ request }) => {
      const { form, record, document } = await signed(request);
      const listed = await call(request, signer(), 'GET', `/api/documents?filter[collection]=${collectionOf(people).name}&filter[record]=${record.id}`);
      expect(listed.status, show(listed)).toBe(200);
      const [found] = resourcesOf(listed);
      expect(found).toMatchObject({ id: document, attributes: { kind: 'form', viewerPages: 0 } });
      const shown = resourceOf(await read(request, form));
      expect(shown.attributes).toMatchObject({ status: 'signed', signature: { method: 'typed', name: 'Ada Example', statement: STATEMENT } });
      expect(shown.relationships?.document).toMatchObject({ data: { type: 'documents', id: document } });
    });

    test('a person who cannot read the number cannot download the form', async ({ request }) => {
      const { document } = await signed(request);
      // Another reader of the record: the signer's own copy never closes.
      const record = await person(request, {}, (await me(request, admin)).id);
      const mine = await start(request, keyOf(base), record.id);
      expect(mine.status, show(mine)).toBe(201);
      const form = resourceOf(mine).id;
      expect((await answer(request, form, { status: 'single' }, admin)).status).toBe(200);
      const live = await review(request, form, admin);
      expect(live.status, show(live)).toBe(201);
      expect((await sign(request, resourceOf(live), {}, admin)).status).toBe(201);
      const [theirs] = await documentIds(request, admin, collectionOf(people), record.id);
      const path = `/api/documents/${theirs}/file`;
      const status = async (id: string) => (await raw(request, signer(), 'GET', id, { Accept: PDF })).status;
      expect(await status(path), 'a reader of every field reads the PDF').toBe(200);
      const grant = await hideField(request, MEMBER_PROFILE, collectionOf(people), 'taxNumber');
      try {
        expect(await until(() => status(path), (s) => s !== 200, 15_000)).toBeGreaterThanOrEqual(403);
        expect(await status(`/api/documents/${document}/file`), 'the signer keeps their copy').toBe(200);
      } finally {
        await unhideField(request, grant);
      }
    });

    test('staff see the status, not the answers', async ({ request }) => {
      const [form] = await started(request);
      expect((await answer(request, form, { fullName: 'Known Only To Ada' })).status).toBe(200);
      const staff = await read(request, form, admin);
      expect(staff.status, show(staff)).toBe(200);
      expect(resourceOf(staff).attributes).toMatchObject({ status: 'draft' });
      expect(resourceOf(staff).attributes).not.toHaveProperty('values');
      expect(JSON.stringify(staff.body)).not.toContain('Known Only To Ada');
    });

    test('removing the read permission does not open signed forms', async ({ request }) => {
      signer();
      const guarded = await template(request, { readPermission: 'DELETE_DOCUMENTS' });
      const record = await person(request, {}, (await me(request, admin)).id);
      const mine = await start(request, keyOf(guarded), record.id);
      expect(mine.status, show(mine)).toBe(201);
      const form = resourceOf(mine).id;
      expect((await answer(request, form, { status: 'single' }, admin)).status).toBe(200);
      expect((await sign(request, resourceOf(await review(request, form, admin)), {}, admin)).status).toBe(201);
      const [document] = await documentIds(request, admin, collectionOf(people), record.id);
      const status = async () => (await raw(request, signer(), 'GET', `/api/documents/${document}/file`, { Accept: PDF })).status;
      expect(await status(), 'the member lacks the permission').toBeGreaterThanOrEqual(403);
      const open = await update(request, admin, `${FORM_TEMPLATES}/${guarded.id}`, 'form-templates', guarded.id, { readPermission: null });
      expect(open.status, show(open)).toBe(200);
      expect(await status(), 'it was signed under the permission').toBeGreaterThanOrEqual(403);
    });
  });

  test.describe('audit', forSlice('p6/17'), () => {
    const events = async (request: APIRequestContext, form: string, expected: number): Promise<Resource[]> => {
      const uuid = storedId('fdo', form);
      const list = async (): Promise<Resource[]> => {
        const listed = await call(request, admin, 'GET', `/api/audit-events?filter[targetType][eq]=form-document&page[size]=200&sort=-occurredAt`);
        expect(listed.status, show(listed)).toBe(200);
        return resourcesOf(listed).filter((event) => event.attributes.targetId === uuid);
      };
      return until(list, (found) => found.length >= expected, 30_000);
    };

    test('events carry no value', async ({ request }) => {
      const { form } = await signed(request);
      const found = await events(request, form, 5);
      const types = found.map((event) => String(event.attributes.eventType));
      for (const type of ['started', 'opened', 'answered', 'reviewed', 'signed']) expect(types).toContain(`form-document.${type}`);
      const text = JSON.stringify(found);
      for (const value of [NUMBER, 'Ada Example', 'single']) expect(text.includes(value), value).toBe(false);
      const answered = found.find((event) => event.attributes.eventType === 'form-document.answered');
      expect(JSON.stringify(answered)).toContain('status');
    });

    test('an open is recorded once per window', async ({ request }) => {
      const [form] = await started(request);
      for (let turn = 0; turn < 3; turn += 1) expect((await read(request, form)).status).toBe(200);
      await events(request, form, 2);
      await new Promise((resolve) => setTimeout(resolve, 2_000));
      const opened = (await events(request, form, 2)).filter((event) => event.attributes.eventType === 'form-document.opened');
      expect(opened).toHaveLength(1);
    });
  });

  test.describe('keep', forSlice('p6/17'), () => {
    /** Asks for, confirms and awaits an erasure of `record`, which `ends` in this status: `PARTIAL` when a record is held. */
    async function erased(request: APIRequestContext, record: Resource, mode: 'anonymize' | 'delete', ends: string): Promise<Resource> {
      const asked = await create(request, admin, '/api/erasure-requests', 'erasure-requests', {
        subjectCollection: collectionOf(people).name, subjectId: storedId(record.id.slice(0, 3), record.id), mode, reasonKey: 'subject-request',
      });
      expect(asked.status, show(asked)).toBe(201);
      const path = `/api/erasure-requests/${resourceOf(asked).id}`;
      const at_ = async (status: string): Promise<Resource> => until(
        async () => resourceOf(await call(request, admin, 'GET', path)), (r) => r.attributes.status === status, 150_000);
      const planned = await at_('PLANNED');
      const total = isRecord(planned.attributes.counts) ? planned.attributes.counts.total : undefined;
      const confirmed = await update(request, admin, path, 'erasure-requests', planned.id, { status: 'CONFIRMED', confirmCounts: total });
      expect(confirmed.status, show(confirmed)).toBe(200);
      const done = await at_(ends);
      expect(done.attributes.status, JSON.stringify(done.attributes)).toBe(ends);
      return done;
    }

    test("a kept form blocks its delete, its record's, its collection's and an erasure", async ({ request }) => {
      test.setTimeout(400_000);
      const shared = people;
      // A collection of its own that nothing else names: a kept document cannot be shortened, so
      // this case leaves the collection and its record behind.
      people = await scratchCollection(request, admin, [
        { name: 'title', type: 'STRING' },
        { name: 'user', type: 'LOOKUP', referenceTarget: 'users' },
      ]);
      try {
        await grantMember(request, people, {});
        const kept = await post(request, item({
          keepDays: 1, rules: [], runAs: null, writes: null,
          fields: [{ name: 'fullName', label: 'Name', type: 'text', prefill: 'title', required: true, place: at(100) }],
        }));
        expect(kept.status, show(kept)).toBe(201);
        const record = await postRecord(request, admin, people, { title: 'Ada Example' }, { user: { data: { type: 'users', id: signerId } } });
        const begun = await start(request, keyOf(resourceOf(kept)), record.id);
        expect(begun.status, show(begun)).toBe(201);
        const done = await sign(request, await reviewed(request, resourceOf(begun).id, { fullName: 'Ada Example' }));
        expect(done.status, show(done)).toBe(201);
        const [document] = await documentIds(request, admin, people, record.id);
        // A signed form outlives its template (R7).
        await deleted(request, admin, `${FORM_TEMPLATES}/${resourceOf(kept).id}`);
        for (const path of [`/api/documents/${document}`, `/api/${people.name}/${record.id}`,
          `/api/collections/${people.id}?confirmDestructive=true`]) {
          const refused = await call(request, admin, 'DELETE', path);
          expect(expectError(refused, 409, 'DOCUMENT_KEPT').meta?.keepUntil, path).toBeTruthy();
        }
        const erasure = await erased(request, record, 'delete', 'PARTIAL');
        expect(erasure.attributes.counts, JSON.stringify(erasure.attributes)).toMatchObject({ held: 1 });
        expect((await call(request, admin, 'GET', `/api/${people.name}/${record.id}`)).status, 'the record stays').toBe(200);
      } finally {
        people = shared;
      }
    });

    test('an anonymized record loses its unsigned forms', async ({ request }) => {
      const [form, record] = await started(request);
      await erased(request, record, 'anonymize', 'COMPLETED');
      expect((await read(request, form)).status).toBe(404);
    });

    test('a legal hold blocks the delete', async ({ request }) => {
      const { document } = await signed(request);
      const placed = await create(request, admin, '/api/legal-holds', 'legal-holds', {
        name: uniqueName('hold'), scopeType: 'collection', collection: collectionOf(people).name,
      });
      expect(placed.status, show(placed)).toBe(201);
      const hold = resourceOf(placed).id;
      expectError(await call(request, admin, 'DELETE', `/api/documents/${document}`), 409, 'RECORD_ON_HOLD');
      const released = await update(request, admin, `/api/legal-holds/${hold}`, 'legal-holds', hold, { status: 'RELEASED' });
      expect(released.status, show(released)).toBe(200);
      await deleted(request, admin, `/api/documents/${document}`);
    });
  });

  test.describe('delete', forSlice('p6/17'), () => {
    test('an unsigned form can be deleted by staff, not by the signer; a signed one cannot', async ({ request }) => {
      // The member signs it and does not hold the template's permission.
      const [form] = await started(request, await template(request, { permission: 'DELETE_DOCUMENTS' }));
      expect((await call(request, signer(), 'DELETE', `${FORM_DOCUMENTS}/${form}`)).status).toBe(403);
      await deleted(request, admin, `${FORM_DOCUMENTS}/${form}`);
      expect((await read(request, form)).status).toBe(404);
      const done = await signed(request);
      expectError(await call(request, admin, 'DELETE', `${FORM_DOCUMENTS}/${done.form}`), 409, 'FORM_DOCUMENT_SIGNED');
    });
  });
});
