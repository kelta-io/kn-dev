/**
 * Draft P6.12 — Documents: PDF templates, generation and previews
 * (spec: kn-dev/specs/p6/12-documents.md, §6 Black-box).
 *
 * Kelta Next only. Black-box through `/api/document-templates`, `/api/document-assets`,
 * `/api/documents` (with `/file` and `/pages/{n}`), `/api/document-previews`,
 * `/api/document-template-options`, the scratch collections' record routes and `/api/flow-runs`.
 * Status (2026-11-24): all 39 cases pass twice in a row on a local test stack (KN_PHASE=6,
 * KN_SLICES=p6/12). Routes, attribute names and error codes are the spec's. `forSlice('p6/12')`
 * skips them until a stack lists the slice (KN_SLICES).
 * The seven layout block cases (spec: kn-dev/specs/p6/18-form-layouts.md §6, part A) are in the same
 * groups under `forSlice('p6/18')`: a stack that lists only p6/12 skips them.
 * Environment: support/api.ts and support/documents.ts. The member cases need MEMBER_TOKEN, the
 * cross-tenant case TENANT_B_*, and the byte budget case PLATFORM_BASE_URL with PLATFORM_TOKEN.
 * The limit cases set tenant A's tenant-scope `documents.*` values for their own duration and put
 * them back; no case writes a platform value, which every tenant inherits. The test stacks seed
 * high platform values of the two generation rates (spec §7), so a rerun within the hour never
 * meets the defaults.
 *
 * One customer collection, an invoice collection with a customer lookup (inverse `invoices`), a
 * line collection (MASTER_DETAIL, inverse `lines`) and a rollup of the lines' quantities serve most
 * cases; each case makes its own invoice records. A case that needs other access or flags makes its
 * own collection and deletes it. Cleanup runs in dependency order and asserts every delete: field
 * grants, jobs, flows, templates, assets, the rollup, then lines, invoices and customers.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import {
  admin,
  anonymous,
  call,
  errorsOf,
  expectError,
  member,
  need,
  platformAdmin,
  resourceOf,
  resourcesOf,
  scratchCollection,
  show,
  tenantB,
  until,
  type Client,
  type Resource,
  type Scratch,
  type ScratchField,
} from '../support/api';
import { grantMember, me, postRecord } from '../support/approvals';
import {
  ASSETS,
  DOCUMENTS,
  JSON_API,
  OPTIONS,
  PDF,
  PNG_1X1,
  SVG,
  TEMPLATES,
  addField,
  cell,
  checkbox,
  createTemplate,
  deleted,
  documentIds,
  drop,
  dropField,
  field,
  firstPage,
  generate,
  generated,
  grid,
  hideField,
  isPngDataUri,
  listDocuments,
  paragraph,
  postAsset,
  postTemplate,
  preview,
  previewed,
  raw,
  sha256Hex,
  spaces,
  templateAttributes,
  text,
  unhideField,
  valueAt,
  snapshotTenantSetting,
  writeProtectedTenantSetting,
  type Node,
} from '../support/documents';
import {
  createFlow,
  createScheduledJob,
  errorNameOf,
  finishedJobRun,
  finishedRun,
  launched,
  outputOf,
  postFlow,
  runNow,
} from '../support/flows';
import { removeTenantSetting, writeTenantSetting } from '../support/retention';
import { forSlice } from '../support/slices';
import { storedId, wire } from '../../support/wire';

const MEMBER_PROFILE = 'Standard User';
const MARKUP = '#pagebreak() #panic("x") *b* _i_ $x$ @ref <b>t</b> #import "@preview/cetz:0.3.0": *';
const CUSTOMER = 'Analytical Engines Ltd';

/** The invoice body: heading, a fields grid, the lines table and the rollup. */
function invoiceBody(): Node[] {
  return [
    { type: 'heading', level: 1, content: [text('Invoice '), field('number')] },
    {
      type: 'fields',
      rows: [
        { label: [text('Customer')], value: [field('customerName')] },
        { label: [text('Amount')], value: [field('amount', { format: { kind: 'currency' } })] },
        { label: [text('Issued')], value: [field('issued', { format: { kind: 'date', dateForm: 'long' } })] },
        { label: [text('Due')], value: [field('dueAt', { format: { kind: 'date', dateForm: 'long' } })] },
        { label: [text('Account')], value: [field('customer.name')] },
      ],
    },
    {
      type: 'table',
      source: 'lines',
      columns: [
        { header: [text('Item')], cell: [field('description')] },
        { header: [text('Qty')], cell: [field('qty')] },
      ],
      sort: [{ path: 'description', direction: 'asc' }],
    },
    paragraph(text('Units: '), field('units')),
  ];
}

/** Template pointers of `invoiceBody()`'s field inlines (a preview's `values`). */
const AT = {
  customer: '/body/1/rows/0/value/0',
  amount: '/body/1/rows/1/value/0',
  issued: '/body/1/rows/2/value/0',
  due: '/body/1/rows/3/value/0',
  account: '/body/1/rows/4/value/0',
  units: '/body/3/content/1',
} as const;

/** The pointer a flow save error names for the generate step's template (spec p3/06 C12). */
const STEP_TEMPLATE = '/data/attributes/definition/states/Generate/parameters/template';

test.describe.configure({ mode: 'serial' });

test.describe('P6.12 documents', forSlice('p6/12'), () => {
  let customers: Scratch | null = null;
  let invoices: Scratch | null = null;
  let lines: Scratch | null = null;
  let rollupAdded = false;
  let account: Resource;
  let base: Resource;
  let memberReads = false;
  const templates: string[] = [];
  const assets: string[] = [];
  const flows: string[] = [];
  const jobs: string[] = [];
  const hidden: string[] = [];

  const inv = (): Scratch => {
    if (invoices === null) throw new Error('the invoice collection was not created');
    return invoices;
  };
  const lineCollection = (): Scratch => {
    if (lines === null) throw new Error('the line collection was not created');
    return lines;
  };
  const customerCollection = (): Scratch => {
    if (customers === null) throw new Error('the customer collection was not created');
    return customers;
  };

  async function customer(request: APIRequestContext, name: string): Promise<Resource> {
    return postRecord(request, admin, customerCollection(), { name });
  }

  async function invoice(
    request: APIRequestContext,
    attributes: Record<string, unknown> = {},
    customerId: string = account.id,
  ): Promise<Resource> {
    return postRecord(
      request,
      admin,
      inv(),
      {
        number: `INV-${Date.now().toString(36)}`,
        customerName: 'Ada Lovelace',
        amount: { amount: '1234.50', currency: 'EUR' },
        issued: '2026-03-04',
        dueAt: '2026-03-04T23:30:00Z',
        secret: 'not for members',
        ...attributes,
      },
      { customer: { data: { type: customerCollection().name, id: customerId } } },
    );
  }

  async function addLine(request: APIRequestContext, invoiceId: string, description: string, qty: number): Promise<void> {
    await postRecord(request, admin, lineCollection(), { description, qty }, {
      invoice: { data: { type: inv().name, id: invoiceId } },
    });
  }

  async function template(request: APIRequestContext, body: readonly Node[], extra: Node = {}): Promise<Resource> {
    const created = await createTemplate(request, admin, templateAttributes(inv().name, body, extra));
    templates.push(created.id);
    return created;
  }

  const keyOf = (resource: Resource): string => String(resource.attributes.key);
  const lineOf = (scratch: Scratch | null): Scratch => {
    if (scratch === null) throw new Error('the collection was not created');
    return scratch;
  };

  /**
   * The member reads customers, invoices and lines (spec p2/04 R9: a new collection is closed to
   * members). The base template shows all three, so a member's generation and read need each.
   */
  async function letMemberRead(request: APIRequestContext): Promise<void> {
    if (memberReads) return;
    await grantMember(request, customerCollection(), {});
    await grantMember(request, inv(), {});
    await grantMember(request, lineCollection(), {});
    memberReads = true;
  }

  /** Runs `body` while `name` is hidden from the member's profile, then shows it again. */
  async function whileHidden<T>(request: APIRequestContext, name: string, body: () => Promise<T>): Promise<T> {
    const grant = await hideField(request, MEMBER_PROFILE, inv(), name);
    hidden.push(grant);
    try {
      return await body();
    } finally {
      hidden.splice(hidden.indexOf(grant), 1);
      await unhideField(request, grant);
    }
  }

  /**
   * Runs `body` with a collection of its own. Afterwards deletes the templates `body` made on it,
   * then the collection (a template's collection is a restrict reference, spec C3).
   */
  async function withCollection<T>(
    request: APIRequestContext,
    fields: readonly ScratchField[],
    body: (scratch: Scratch, templateOn: (nodes: readonly Node[]) => Promise<Resource>) => Promise<T>,
  ): Promise<T> {
    const scratch = await scratchCollection(request, admin, fields);
    const made: string[] = [];
    try {
      return await body(scratch, async (nodes) => {
        const created = await createTemplate(request, admin, templateAttributes(scratch.name, nodes));
        made.push(created.id);
        return created;
      });
    } finally {
      for (const id of made) await deleted(request, admin, `${TEMPLATES}/${id}`);
      await drop(request, scratch);
    }
  }

  test.beforeAll(async ({ request }) => {
    test.setTimeout(180_000);
    customers = await scratchCollection(request, admin, [{ name: 'name', type: 'STRING' }]);
    invoices = await scratchCollection(request, admin, [
      { name: 'number', type: 'STRING' },
      { name: 'customerName', type: 'STRING' },
      { name: 'amount', type: 'MONEY', money: { currency: { mode: 'variable' } } },
      { name: 'issued', type: 'DATE' },
      { name: 'dueAt', type: 'DATETIME' },
      { name: 'secret', type: 'STRING' },
      { name: 'customer', type: 'LOOKUP', referenceTarget: customers.name, inverseName: 'invoices' },
    ]);
    lines = await scratchCollection(request, admin, [
      { name: 'description', type: 'STRING' },
      { name: 'qty', type: 'INTEGER' },
      { name: 'invoice', type: 'MASTER_DETAIL', referenceTarget: invoices.name, inverseName: 'lines' },
    ]);
    await addField(request, admin, invoices, {
      name: 'units',
      type: 'ROLLUP_SUMMARY',
      rollup: { childCollection: lines.name, relationshipField: 'invoice', function: 'SUM', field: 'qty' },
    });
    rollupAdded = true;
    account = await customer(request, CUSTOMER);
    base = await template(request, invoiceBody(), {
      footer: [paragraph({ type: 'pageNumber' }, text(' / '), { type: 'pageCount' })],
    });
  });

  test.afterAll(async ({ request }) => {
    test.setTimeout(180_000);
    // Dependency order (a job names its flow, a flow its template, a template its collection and
    // assets, the rollup the line collection, a line its invoice, an invoice its customer). Every
    // step runs and asserts; the failures are reported together.
    const failures: string[] = [];
    const step = async (what: string, run: () => Promise<void>): Promise<void> => {
      try {
        await run();
      } catch (error) {
        failures.push(`${what}: ${error instanceof Error ? error.message : String(error)}`);
      }
    };
    for (const grant of hidden.splice(0)) await step(`field grant ${grant}`, () => unhideField(request, grant));
    for (const id of jobs.splice(0)) await step(`job ${id}`, () => deleted(request, admin, `/api/scheduled-jobs/${id}`));
    for (const id of flows.splice(0)) await step(`flow ${id}`, () => deleted(request, admin, `/api/flows/${id}`));
    for (const id of templates.splice(0)) await step(`template ${id}`, () => deleted(request, admin, `${TEMPLATES}/${id}`));
    for (const id of assets.splice(0)) await step(`asset ${id}`, () => deleted(request, admin, `${ASSETS}/${id}`));
    if (rollupAdded && invoices !== null) await step('the units rollup', () => dropField(request, inv(), 'units'));
    // A collection's delete deletes its documents (spec C28).
    await step('lines', () => drop(request, lines));
    await step('invoices', () => drop(request, invoices));
    await step('customers', () => drop(request, customers));
    expect(failures, 'every cleanup step succeeds').toEqual([]);
  });

  test.describe('templates', () => {
    test('a template is a config item with versions', async ({ request }) => {
      const created = await template(request, invoiceBody());
      const read = await raw(request, admin, 'GET', `${TEMPLATES}/${created.id}`, { Accept: JSON_API });
      expect(read.status).toBe(200);
      const etag = read.headers.etag;
      expect(etag, 'a config item answers its ETag').toBeTruthy();
      const patched = await raw(request, admin, 'PATCH', `${TEMPLATES}/${created.id}`, { Accept: JSON_API, 'If-Match': etag }, {
        data: { type: 'document-templates', id: created.id, attributes: { label: 'Acceptance document v2' } },
      });
      expect(patched.status, patched.bytes.toString('utf8')).toBe(200);
      const history = await call(request, admin, 'GET', `${TEMPLATES}/${created.id}/_history`);
      expect(history.status, show(history)).toBe(200);
      expect(resourcesOf(history)).toHaveLength(2);
      const record = await invoice(request);
      const document = await generated(request, admin, { template: keyOf(created), collection: inv().name, record: record.id });
      expect(document.attributes.templateVersion, 'the document names the version that rendered it').toBe(2);
    });

    test('an unknown path is refused at save at its pointer', async ({ request }) => {
      const refused = await postTemplate(request, admin, templateAttributes(inv().name, [paragraph(field('noSuchField'))]));
      expectError(refused, 400, 'documentPathUnknown', '/data/attributes/body/0/content/0/path');
    });

    test('a to-many path outside a table is refused', async ({ request }) => {
      const refused = await postTemplate(request, admin, templateAttributes(inv().name, [paragraph(field('lines.description'))]));
      expectError(refused, 400, 'documentPathNotAllowed', '/data/attributes/body/0/content/0/path');
    });

    test('an encrypted field cannot be merged', async ({ request }) => {
      const fields: ScratchField[] = [
        { name: 'title', type: 'STRING' },
        { name: 'sealed', type: 'STRING', encrypted: true },
      ];
      await withCollection(request, fields, async (sealed) => {
        const result = await postTemplate(request, admin, templateAttributes(sealed.name, [paragraph(field('sealed'))]));
        // A wrong build's template would hold the collection: delete it before the collection goes.
        if (result.status === 201) await deleted(request, admin, `${TEMPLATES}/${resourceOf(result).id}`);
        const refused = expectError(result, 400, 'documentFieldNotMergeable', '/data/attributes/body/0/content/0/path');
        expect(refused.meta).toMatchObject({ reason: 'protected' });
      });
    });

    test('an asset that does not exist is refused', async ({ request }) => {
      const refused = await postTemplate(request, admin, templateAttributes(inv().name, [{ type: 'image', asset: 'acc-no-such-asset' }]));
      expectError(refused, 400, 'reference', '/data/attributes/body/0/asset');
    });

    test('an asset must be PNG or JPEG by its bytes', async ({ request }) => {
      expectError(await postAsset(request, admin, SVG, 'image/png'), 400, 'documentAssetType', '/data/attributes/content');
      const stored = await postAsset(request, admin, PNG_1X1, 'image/png');
      expect(stored.status, show(stored)).toBe(201);
      const asset = resourceOf(stored);
      assets.push(asset.id);
      const withImage = await template(request, [{ type: 'image', asset: String(asset.attributes.key), width: { mm: 20 } }]);
      const record = await invoice(request);
      await generated(request, admin, { template: keyOf(withImage), collection: inv().name, record: record.id });
    });

    test('a member cannot write a template', async ({ request }) => {
      const asMember = need(member, 'MEMBER_TOKEN is not set');
      expectError(await postTemplate(request, asMember, templateAttributes(inv().name, invoiceBody())), 403, 'FORBIDDEN');
    });

    test('template options list only templates the caller may use', async ({ request }) => {
      // "May use": active, the caller holds its permission, and the caller reads its collection.
      const asMember = need(member, 'MEMBER_TOKEN is not set');
      await letMemberRead(request);
      const inactive = await template(request, invoiceBody(), { active: false });
      const gated = await template(request, invoiceBody(), { permission: 'CUSTOMIZE_APPLICATION' });
      const keysFor = async (client: Client): Promise<string[]> => {
        const listed = await call(request, client, 'GET', `${OPTIONS}?filter[collection]=${inv().name}`);
        expect(listed.status, show(listed)).toBe(200);
        return resourcesOf(listed).map((option) => String(option.attributes.key));
      };
      const forAdmin = await keysFor(admin);
      expect(forAdmin).toEqual(expect.arrayContaining([keyOf(base), keyOf(gated)]));
      expect(forAdmin).not.toContain(keyOf(inactive));
      const forMember = await keysFor(asMember);
      expect(forMember).toContain(keyOf(base));
      expect(forMember).not.toContain(keyOf(gated));
      expect(forMember).not.toContain(keyOf(inactive));
    });

    test('a grid with a gap, an overlap or a long span is refused at its cell', forSlice('p6/18'), async ({ request }) => {
      const cases: readonly [string, Node, string][] = [
        // The second row covers one column of two: no cell to name, so the row's cells.
        ['gap', grid(2, [cell(), cell()], [cell()]), '/rows/1/cells'],
        // Two columns wide, and the second is under the cell that spans from above.
        ['overlap', grid(2, [cell(), cell([], { rowSpan: 2 })], [cell([], { colSpan: 2 })]), '/rows/1/cells/0'],
        ['span', grid(2, [cell(), cell([], { colSpan: 2 })]), '/rows/0/cells/1'],
      ];
      for (const [reason, block, at] of cases) {
        const result = await postTemplate(request, admin, templateAttributes(inv().name, [block]));
        if (result.status === 201) templates.push(resourceOf(result).id);
        const refused = expectError(result, 400, 'documentGridInvalid', `/data/attributes/body/0${at}`);
        expect(refused.meta).toMatchObject({ reason });
      }
    });

    test('an unknown path inside a cell is refused at its pointer', forSlice('p6/18'), async ({ request }) => {
      const body = [grid(2, [cell(), cell([paragraph(text('No. '), field('noSuchField'))])])];
      const refused = await postTemplate(request, admin, templateAttributes(inv().name, body));
      expectError(refused, 400, 'documentPathUnknown', '/data/attributes/body/0/rows/0/cells/1/blocks/0/content/1/path');
    });

    test('an encrypted field cannot be merged inside a grid', forSlice('p6/18'), async ({ request }) => {
      const fields: ScratchField[] = [
        { name: 'title', type: 'STRING' },
        { name: 'sealed', type: 'STRING', encrypted: true },
      ];
      await withCollection(request, fields, async (sealed) => {
        const body = [grid(1, [cell([paragraph(field('sealed'))])])];
        const result = await postTemplate(request, admin, templateAttributes(sealed.name, body));
        if (result.status === 201) await deleted(request, admin, `${TEMPLATES}/${resourceOf(result).id}`);
        const refused = expectError(
          result,
          400,
          'documentFieldNotMergeable',
          '/data/attributes/body/0/rows/0/cells/0/blocks/0/content/0/path',
        );
        expect(refused.meta).toMatchObject({ reason: 'protected' });
      });
    });
  });

  test.describe('generate', () => {
    test('generating from a record stores a PDF document', async ({ request }) => {
      const record = await invoice(request);
      await addLine(request, record.id, 'Widget', 2);
      const result = await generate(request, admin, { template: keyOf(base), collection: inv().name, record: record.id });
      expect(result.status, show(result)).toBe(201);
      expect(result.headers.location).toMatch(/\/api\/documents\/[^/]+$/);
      const document = resourceOf(result);
      expect(document.type).toBe('documents');
      expect(document.attributes).toMatchObject({
        template: keyOf(base),
        collection: inv().name,
        record: record.id,
        generatedVia: 'api',
      });
      expect(String(document.attributes.name)).toMatch(/\.pdf$/);
      expect(Number(document.attributes.pageCount)).toBeGreaterThanOrEqual(1);
      expect(Number(document.attributes.byteSize)).toBeGreaterThan(0);
      expect(String(document.attributes.sha256)).toMatch(/^[0-9a-f]{64}$/);
      expect(document.attributes, 'the fields used are never served').not.toHaveProperty('fieldsUsed');
      expect(document.attributes, 'the records used are never served').not.toHaveProperty('recordsUsed');
      const again = await call(request, admin, 'GET', `${DOCUMENTS}/${document.id}`);
      expect(again.status, show(again)).toBe(200);
      expect(resourceOf(again).id).toBe(document.id);
    });

    test("the file downloads as a PDF attachment with the document's name", async ({ request }) => {
      const record = await invoice(request);
      const document = await generated(request, admin, { template: keyOf(base), collection: inv().name, record: record.id });
      const file = await raw(request, admin, 'GET', `${DOCUMENTS}/${document.id}/file`, { Accept: PDF });
      expect(file.status).toBe(200);
      expect(file.headers['content-type']).toMatch(/^application\/pdf/);
      expect(file.headers['content-disposition']).toMatch(/^attachment;/);
      expect(file.headers['content-disposition']).toContain('.pdf');
      expect(file.headers['cache-control']).toContain('no-store');
      expect(file.headers['x-content-type-options']).toBe('nosniff');
      expect(file.bytes.subarray(0, 5).toString('latin1')).toBe('%PDF-');
      expect(sha256Hex(file.bytes)).toBe(document.attributes.sha256);
      const refused = await raw(request, admin, 'GET', `${DOCUMENTS}/${document.id}/file`, { Accept: JSON_API });
      expect(refused.status, 'an Accept that excludes application/pdf').toBe(406);
    });

    test("the record's documents list newest first and need both filters", async ({ request }) => {
      const record = await invoice(request);
      const input = { template: keyOf(base), collection: inv().name, record: record.id };
      const first = await generated(request, admin, input);
      const second = await generated(request, admin, input);
      expect(await documentIds(request, admin, inv(), record.id)).toEqual([second.id, first.id]);
      const unfiltered = await call(request, admin, 'GET', `${DOCUMENTS}?filter[collection]=${inv().name}`);
      expect(unfiltered.status, show(unfiltered)).toBe(400);
      expect(errorsOf(unfiltered).some((error) => error.source?.parameter === 'filter[record]'), show(unfiltered)).toBe(true);
    });

    test('ids are wire ids, and a bare UUID is refused', async ({ request }) => {
      const record = await invoice(request);
      const bare = storedId(record.id.slice(0, 3), record.id);
      const input = { template: keyOf(base), collection: inv().name, record: record.id };
      const document = await generated(request, admin, input);
      expect(document.id).toMatch(/^gdo_[0-9A-Za-z]{22}$/);
      expect(document.attributes.record).toBe(record.id);
      const at = '/data/attributes/record';
      expectError(await generate(request, admin, { ...input, record: bare }), 400, 'INVALID_ID', at);
      expectError(await generate(request, admin, { ...input, record: account.id }), 400, 'INVALID_ID', at);
      const listed = await call(request, admin, 'GET', `${DOCUMENTS}?filter[collection]=${inv().name}&filter[record]=${bare}`);
      expectError(listed, 400, 'INVALID_QUERY');
      expectError(await call(request, admin, 'GET', `${DOCUMENTS}/${storedId('gdo', document.id)}`), 404, 'NOT_FOUND');
    });

    test('an idempotency key repeats the same document, and another use of it is 409', async ({ request }) => {
      const record = await invoice(request);
      const other = await invoice(request);
      const idempotencyKey = `acc-${Date.now().toString(36)}`;
      const input = { template: keyOf(base), collection: inv().name, record: record.id, idempotencyKey };
      const first = await generated(request, admin, input);
      const replay = await generate(request, admin, input);
      expect(replay.status, show(replay)).toBe(200);
      expect(resourceOf(replay).id).toBe(first.id);
      expect(replay.body.meta, 'the top-level meta').toMatchObject({ replayed: true });
      expect(await documentIds(request, admin, inv(), record.id)).toEqual([first.id]);
      expectError(await generate(request, admin, { ...input, record: other.id }), 409, 'IDEMPOTENCY_KEY_REUSED');
    });

    test('a record the caller cannot read is 404, and anonymous is 401', async ({ request }) => {
      const asMember = need(member, 'MEMBER_TOKEN is not set');
      await withCollection(request, [{ name: 'title', type: 'STRING' }], async (closed, templateOn) => {
        const closedTemplate = await templateOn([paragraph(field('title'))]);
        const record = await postRecord(request, admin, closed, { title: 'members cannot read me' });
        const input = { template: keyOf(closedTemplate), collection: closed.name, record: record.id };
        expectError(await generate(request, asMember, input), 404, 'NOT_FOUND');
        const missing = wire(record.id.slice(0, 3), '01900000-0000-7000-8000-000000000000');
        expectError(await generate(request, admin, { ...input, record: missing }), 404, 'NOT_FOUND');
        expect((await generate(request, anonymous, input)).status).toBe(401);
      });
    });

    test("an inactive template or another collection's is 422", async ({ request }) => {
      const record = await invoice(request);
      const inactive = await template(request, invoiceBody(), { active: false });
      const at = '/data/attributes/template';
      expectError(
        await generate(request, admin, { template: keyOf(inactive), collection: inv().name, record: record.id }),
        422,
        'DOCUMENT_TEMPLATE_UNAVAILABLE',
        at,
      );
      expectError(
        await generate(request, admin, { template: keyOf(base), collection: lineCollection().name, record: record.id }),
        422,
        'DOCUMENT_TEMPLATE_UNAVAILABLE',
        at,
      );
      expectError(
        await generate(request, admin, { template: 'acc-no-such-template', collection: inv().name, record: record.id }),
        422,
        'DOCUMENT_TEMPLATE_UNAVAILABLE',
        at,
      );
    });

    test('a template whose permission the caller lacks is unavailable', async ({ request }) => {
      // One answer for a gated template and an unknown one, so a member cannot tell them apart.
      const asMember = need(member, 'MEMBER_TOKEN is not set');
      await letMemberRead(request);
      const gated = await template(request, invoiceBody(), { permission: 'CUSTOMIZE_APPLICATION' });
      const record = await invoice(request);
      expectError(
        await generate(request, asMember, { template: keyOf(gated), collection: inv().name, record: record.id }),
        422,
        'DOCUMENT_TEMPLATE_UNAVAILABLE',
        '/data/attributes/template',
      );
      await generated(request, asMember, { template: keyOf(base), collection: inv().name, record: record.id });
    });

    test('a field hidden from the generator is 422 and nothing is stored', async ({ request }) => {
      const asMember = need(member, 'MEMBER_TOKEN is not set');
      await letMemberRead(request);
      const withSecret = await template(request, [paragraph(text('Secret: '), field('secret'))]);
      // The probe record waits out the grant's propagation; the asserted record is never generated before it.
      const probe = await invoice(request);
      const record = await invoice(request);
      const input = { template: keyOf(withSecret), collection: inv().name, record: record.id };
      await whileHidden(request, 'secret', async () => {
        await expect
          .poll(async () => (await generate(request, asMember, { ...input, record: probe.id })).status, { timeout: 15_000 })
          .toBe(422);
        const refused = expectError(await generate(request, asMember, input), 422, 'DOCUMENT_FIELD_HIDDEN');
        expect(refused.meta?.pointer, 'the template pointer, never the field name').toBe('/body/0/content/1');
        expect(refused.detail ?? '').not.toContain('secret');
      });
      expect(await documentIds(request, admin, inv(), record.id)).toEqual([]);
    });

    test('more table rows than the setting is 422 DOCUMENT_DATA_TOO_LARGE', async ({ request }) => {
      const record = await invoice(request);
      for (const [description, qty] of [['a', 1], ['b', 2], ['c', 3]] as const) await addLine(request, record.id, description, qty);
      const set = await writeTenantSetting(request, admin, 'documents.max-table-rows', 2);
      expect([200, 201], show(set)).toContain(set.status);
      try {
        const refused = expectError(
          await generate(request, admin, { template: keyOf(base), collection: inv().name, record: record.id }),
          422,
          'DOCUMENT_DATA_TOO_LARGE',
        );
        expect(refused.meta).toMatchObject({ reason: 'rows', limit: 2 });
      } finally {
        await removeTenantSetting(request, admin, 'documents.max-table-rows');
      }
    });

    test('more pages than the setting is 422 DOCUMENT_TOO_LARGE', async ({ request }) => {
      const twoPages = await template(request, [paragraph(text('one')), { type: 'pageBreak' }, paragraph(text('two'))]);
      const record = await invoice(request);
      const set = await writeTenantSetting(request, admin, 'documents.max-pages', 1);
      expect([200, 201], show(set)).toContain(set.status);
      try {
        const refused = expectError(
          await generate(request, admin, { template: keyOf(twoPages), collection: inv().name, record: record.id }),
          422,
          'DOCUMENT_TOO_LARGE',
        );
        expect(refused.meta).toMatchObject({ reason: 'pages', limit: 1 });
        expect(await documentIds(request, admin, inv(), record.id)).toEqual([]);
      } finally {
        await removeTenantSetting(request, admin, 'documents.max-pages');
      }
    });

    test('the tenant byte budget is 422 and a tenant admin cannot raise it', async ({ request }) => {
      const operator = need(platformAdmin, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN');
      // A protected tenant-scope value (spec C23, C35); both values are inside its range.
      // Taken before the tenant admin's write, so a broken build that accepts it is undone and an
      // earlier value is put back, not removed.
      const restore = await snapshotTenantSetting(request, operator, 'documents.max-tenant-bytes');
      try {
        const raised = await writeTenantSetting(request, admin, 'documents.max-tenant-bytes', 10 ** 12);
        expect(raised.status, show(raised)).toBe(403);
        const record = await invoice(request);
        await writeProtectedTenantSetting(request, operator, 'documents.max-tenant-bytes', 1);
        const body = { template: keyOf(base), collection: inv().name, record: record.id };
        await expect
          .poll(async () => errorsOf(await generate(request, admin, body)).map((error) => error.code), { timeout: 15_000 })
          .toContain('DOCUMENTS_STORAGE_FULL');
        expectError(await generate(request, admin, body), 422, 'DOCUMENTS_STORAGE_FULL');
      } finally {
        await restore();
      }
    });

    test("a user's generations per hour are limited", async ({ request }) => {
      // The member generates little, so under the default (120) a call is admitted; at a limit of 1
      // the member, who now has at least one generation this hour, is refused.
      const asMember = need(member, 'MEMBER_TOKEN is not set');
      await letMemberRead(request);
      const record = await invoice(request);
      const input = { template: keyOf(base), collection: inv().name, record: record.id };
      await generated(request, asMember, input);
      const set = await writeTenantSetting(request, admin, 'documents.generate.max-per-user-per-hour', 1);
      expect([200, 201], show(set)).toContain(set.status);
      try {
        await expect.poll(async () => (await generate(request, asMember, input)).status, { timeout: 15_000 }).toBe(429);
        const limited = await generate(request, asMember, input);
        expectError(limited, 429, 'DOCUMENT_RATE_LIMITED');
        expect(Number(limited.headers['retry-after'])).toBeGreaterThan(0);
      } finally {
        await removeTenantSetting(request, admin, 'documents.generate.max-per-user-per-hour');
      }
    });

    test('values that look like markup render as text', async ({ request }) => {
      const plainRecord = await invoice(request, { customerName: 'Plain customer' });
      await addLine(request, plainRecord.id, 'Plain line', 1);
      const markupRecord = await invoice(request, { customerName: MARKUP });
      await addLine(request, markupRecord.id, MARKUP, 1);
      const plain = await generated(request, admin, { template: keyOf(base), collection: inv().name, record: plainRecord.id });
      const marked = await generated(request, admin, { template: keyOf(base), collection: inv().name, record: markupRecord.id });
      expect(marked.attributes.pageCount, 'a #pagebreak() in a value breaks no page').toBe(plain.attributes.pageCount);
      const shown = await previewed(request, admin, { template: keyOf(base), record: markupRecord.id });
      expect(valueAt(shown, AT.customer)).toBe(MARKUP);
    });

    test('generating writes no record history', async ({ request }) => {
      await withCollection(request, [{ name: 'title', type: 'STRING' }], async (tracked, templateOn) => {
        const flagged = await call(request, admin, 'PATCH', `/api/collections/${tracked.id}`, {
          data: { type: 'collections', id: tracked.id, attributes: { trackHistory: true } },
        });
        expect(flagged.status, show(flagged)).toBe(200);
        const own = await templateOn([paragraph(field('title'))]);
        // The flag reaches the writer through the definition version: wait for the first version.
        const record = await postRecord(request, admin, tracked, { title: 'tracked' });
        const historyPath = `/api/${tracked.name}/${record.id}/_history`;
        const before = await until(
          () => call(request, admin, 'GET', historyPath),
          (result) => resourcesOf(result).length > 0,
          30_000,
        );
        const versions = resourcesOf(before).length;
        expect(versions, show(before)).toBeGreaterThan(0);
        await generated(request, admin, { template: keyOf(own), collection: tracked.name, record: record.id });
        const after = await call(request, admin, 'GET', historyPath);
        expect(after.status, show(after)).toBe(200);
        expect(resourcesOf(after), 'a document is not a record write').toHaveLength(versions);
      });
    });

    test('content taller than an exact row is a warning', forSlice('p6/18'), async ({ request }) => {
      const record = await invoice(request);
      const warningsAt = async (exact: number): Promise<unknown> => {
        const lines = ['one', 'two', 'three', 'four'].map((line) => paragraph(text(line)));
        const made = await template(request, [
          { type: 'grid', columns: [{ mm: 60 }], rows: [{ height: { exact }, cells: [cell(lines)] }] },
        ]);
        const document = await generated(request, admin, { template: keyOf(made), collection: inv().name, record: record.id });
        return document.attributes.warnings;
      };
      expect(await warningsAt(8)).toEqual([{ code: 'cellOverflow', count: expect.any(Number) }]);
      expect(await warningsAt(60)).toEqual([]);
    });
  });

  test.describe('preview', () => {
    test('a preview renders an unsaved definition and stores nothing', async ({ request }) => {
      const record = await invoice(request);
      const result = await preview(request, admin, { definition: templateAttributes(inv().name, invoiceBody()), record: record.id });
      expect(result.status, show(result)).toBe(201);
      expect(result.headers.location, 'a preview is not stored').toBeUndefined();
      const answer = resourceOf(result);
      expect(Number(answer.attributes.pageCount)).toBeGreaterThanOrEqual(1);
      const pages = answer.attributes.pages;
      expect(Array.isArray(pages) && pages.length === 1, JSON.stringify(answer.attributes)).toBe(true);
      expect(isPngDataUri((pages as Record<string, unknown>[])[0].image)).toBe(true);
      expect(await documentIds(request, admin, inv(), record.id)).toEqual([]);
    });

    test("values are formatted for the template's locale", async ({ request }) => {
      const record = await invoice(request);
      const inLocale = async (value: string): Promise<Resource> =>
        previewed(request, admin, {
          definition: templateAttributes(inv().name, invoiceBody(), { locale: { source: 'fixed', value }, timeZone: { source: 'fixed', value: 'UTC' } }),
          record: record.id,
        });
      const english = await inLocale('en_US');
      expect(spaces(valueAt(english, AT.amount))).toBe('€1,234.50');
      expect(valueAt(english, AT.issued)).toBe('March 4, 2026');
      const dutch = await inLocale('nl_NL');
      expect(spaces(valueAt(dutch, AT.amount))).toBe('€ 1.234,50');
      expect(valueAt(dutch, AT.issued)).toBe('4 maart 2026');
    });

    test("a datetime is shown in the template's time zone", async ({ request }) => {
      const record = await invoice(request, { dueAt: '2026-03-04T23:30:00Z' });
      const inZone = async (value: string): Promise<string | undefined> =>
        valueAt(
          await previewed(request, admin, {
            definition: templateAttributes(inv().name, invoiceBody(), { locale: { source: 'fixed', value: 'en_US' }, timeZone: { source: 'fixed', value } }),
            record: record.id,
          }),
          AT.due,
        );
      expect(await inZone('UTC')).toBe('March 4, 2026');
      expect(await inZone('Europe/Amsterdam')).toBe('March 5, 2026');
    });

    test("totals come from the record's rollup field", async ({ request }) => {
      // A rollup with no format prints the fewest fraction digits that show it (spec C12).
      const record = await invoice(request);
      for (const [description, qty] of [['a', 1], ['b', 2], ['c', 3]] as const) await addLine(request, record.id, description, qty);
      await expect
        .poll(async () => valueAt(await previewed(request, admin, { template: keyOf(base), record: record.id }), AT.units), { timeout: 15_000 })
        .toBe('6');
    });

    test("a related record's field is merged", async ({ request }) => {
      const other = await customer(request, 'Difference Engines BV');
      const record = await invoice(request, {}, other.id);
      const shown = await previewed(request, admin, { template: keyOf(base), record: record.id });
      expect(valueAt(shown, AT.account)).toBe('Difference Engines BV');
    });

    test('a member cannot preview', async ({ request }) => {
      const asMember = need(member, 'MEMBER_TOKEN is not set');
      await letMemberRead(request);
      const record = await invoice(request);
      expectError(await preview(request, asMember, { template: keyOf(base), record: record.id }), 403, 'FORBIDDEN');
    });

    test('an unknown path in a definition is 400 at its pointer', async ({ request }) => {
      const record = await invoice(request);
      expectError(
        await preview(request, admin, { definition: templateAttributes(inv().name, [paragraph(field('noSuchField'))]), record: record.id }),
        400,
        'documentPathUnknown',
        '/data/attributes/definition/body/0/content/0/path',
      );
    });

    test('a grid draws its cells', forSlice('p6/18'), async ({ request }) => {
      const record = await invoice(request);
      const line = { width: 1 };
      const drawn = async (extra: Node, merged: Node): Promise<Resource> =>
        previewed(request, admin, {
          definition: templateAttributes(inv().name, [
            grid(2, [cell([paragraph(field('customerName'))], extra), cell([paragraph(text('Number'))])], [
              cell([paragraph(field('number'))], merged),
              ...(merged.colSpan === undefined ? [cell()] : []),
            ]),
          ]),
          record: record.id,
        });
      const plain = await drawn({}, {});
      expect(valueAt(plain, '/body/0/rows/0/cells/0/blocks/0/content/0')).toBe('Ada Lovelace');
      expect(valueAt(plain, '/body/0/rows/1/cells/0/blocks/0/content/0')).toBe(record.attributes.number);
      expect(plain.attributes.warnings).toEqual([]);
      // The same request draws the same page, so a page that differs shows what was asked for.
      expect(firstPage(await drawn({}, {}))).toBe(firstPage(plain));
      const looks: readonly [Node, Node][] = [
        [{ fill: { color: '#ffcc00' } }, {}],
        [{ borders: { top: line, right: line, bottom: line, left: line } }, {}],
        [{ size: 20 }, {}],
        [{ padding: { left: 10 } }, {}],
        [{}, { colSpan: 2, align: 'end' }],
      ];
      const pages = [firstPage(plain)];
      for (const [extra, merged] of looks) pages.push(firstPage(await drawn(extra, merged)));
      expect(new Set(pages).size, 'every look is drawn, each its own way').toBe(looks.length + 1);
    });

    test('a checkbox follows its condition', forSlice('p6/18'), async ({ request }) => {
      const record = await invoice(request);
      const drawn = async (when: Node): Promise<string> =>
        firstPage(
          await previewed(request, admin, {
            definition: templateAttributes(inv().name, [grid(1, [cell([paragraph(checkbox(when), text(' Ada'))])])]),
            record: record.id,
          }),
        );
      const ticked = await drawn({ path: 'number', op: 'isNotNull' });
      const empty = await drawn({ path: 'number', op: 'isNull' });
      expect(ticked).not.toBe(empty);
      expect(await drawn({ path: 'customerName', op: 'eq', value: 'Ada Lovelace' })).toBe(ticked);
      expect(await drawn({ path: 'customerName', op: 'eq', value: 'Someone else' })).toBe(empty);
    });

    test('a checkbox in a table row reads its row', forSlice('p6/18'), async ({ request }) => {
      const record = await invoice(request);
      await addLine(request, record.id, 'a', 1);
      await addLine(request, record.id, 'b', 2);
      const drawn = async (when: Node): Promise<string> =>
        firstPage(
          await previewed(request, admin, {
            definition: templateAttributes(inv().name, [
              {
                type: 'table',
                source: 'lines',
                columns: [{ header: [text('Many')], cell: [checkbox(when)] }],
                sort: [{ path: 'description', direction: 'asc' }],
              },
            ]),
            record: record.id,
          }),
        );
      const second = await drawn({ path: 'qty', op: 'gt', value: 1 });
      expect(await drawn({ path: 'qty', op: 'eq', value: 2 })).toBe(second);
      const others = [
        await drawn({ path: 'qty', op: 'eq', value: 1 }),
        await drawn({ path: 'qty', op: 'gt', value: 0 }),
        await drawn({ path: 'qty', op: 'gt', value: 2 }),
      ];
      expect(new Set([second, ...others]).size, 'the first row, the second, both and neither differ').toBe(4);
    });
  });

  test.describe('read', () => {
    test('a reader who cannot see a field the document used gets 404 and an unlisted document', async ({ request }) => {
      const asMember = need(member, 'MEMBER_TOKEN is not set');
      await letMemberRead(request);
      const withSecret = await template(request, [paragraph(text('Secret: '), field('secret'))]);
      const record = await invoice(request);
      const document = await generated(request, admin, { template: keyOf(withSecret), collection: inv().name, record: record.id });
      const plain = await generated(request, admin, { template: keyOf(base), collection: inv().name, record: record.id });
      const path = `${DOCUMENTS}/${document.id}`;
      await expect.poll(async () => (await call(request, asMember, 'GET', path)).status, { timeout: 15_000 }).toBe(200);
      await whileHidden(request, 'secret', async () => {
        await expect.poll(async () => (await call(request, asMember, 'GET', path)).status, { timeout: 15_000 }).toBe(404);
        const file = await raw(request, asMember, 'GET', `${path}/file`, { Accept: PDF });
        expect(file.status, 'the file answers as the document does').toBe(404);
        const listed = await listDocuments(request, asMember, inv(), record.id);
        expect(listed.status, show(listed)).toBe(200);
        expect(resourcesOf(listed).map((item) => item.id)).toEqual([plain.id]);
        expect((await call(request, admin, 'GET', path)).status, 'the admin still sees the field').toBe(200);
      });
    });

    test('a reader who cannot read the related records gets 404', async ({ request }) => {
      // The member reads both collections, but owner scope hides the admin's child rows: only
      // check (3) of spec C24, the records used, can refuse the document.
      const asMember = need(member, 'MEMBER_TOKEN is not set');
      const memberId = (await me(request, asMember)).id;
      const adminId = (await me(request, admin)).id;
      const parents = await scratchCollection(request, admin, [{ name: 'title', type: 'STRING' }]);
      let children: Scratch | null = null;
      const made: string[] = [];
      try {
        children = await scratchCollection(request, admin, [
          { name: 'label', type: 'STRING' },
          { name: 'parent', type: 'MASTER_DETAIL', referenceTarget: parents.name, inverseName: 'children' },
          { name: 'owner', type: 'LOOKUP', referenceTarget: 'users' },
        ]);
        const scoped = await call(request, admin, 'PATCH', `/api/collections/${children.id}`, {
          data: { type: 'collections', id: children.id, attributes: { ownerField: 'owner', ownerScope: 'ALL', ownerScopeReads: true } },
        });
        expect(scoped.status, show(scoped)).toBe(200);
        await grantMember(request, parents, {});
        await grantMember(request, children, {});
        const withChildren = await createTemplate(
          request,
          admin,
          templateAttributes(parents.name, [
            paragraph(field('title')),
            { type: 'table', source: 'children', columns: [{ header: [text('Label')], cell: [field('label')] }] },
          ]),
        );
        made.push(withChildren.id);
        const child = async (parentId: string, label: string, owner: string): Promise<void> => {
          await postRecord(request, admin, lineOf(children), { label }, {
            parent: { data: { type: parents.name, id: parentId } },
            owner: { data: { type: 'users', id: owner } },
          });
        };
        const open = await postRecord(request, admin, parents, { title: 'every child is the member\'s' });
        await child(open.id, 'the member reads me', memberId);
        const mixed = await postRecord(request, admin, parents, { title: 'one child is the admin\'s' });
        await child(mixed.id, 'the member reads me', memberId);
        await child(mixed.id, 'the member does not read me', adminId);
        const input = { template: keyOf(withChildren), collection: parents.name };
        const readable = await generated(request, admin, { ...input, record: open.id });
        const hidden = await generated(request, admin, { ...input, record: mixed.id });
        expect((await call(request, asMember, 'GET', `${DOCUMENTS}/${readable.id}`)).status, 'every child readable').toBe(200);
        expectError(await call(request, asMember, 'GET', `${DOCUMENTS}/${hidden.id}`), 404, 'NOT_FOUND');
        expect((await raw(request, asMember, 'GET', `${DOCUMENTS}/${hidden.id}/file`, { Accept: PDF })).status).toBe(404);
        expect(await documentIds(request, asMember, parents, mixed.id)).toEqual([]);
        expect(await documentIds(request, admin, parents, mixed.id)).toEqual([hidden.id]);
      } finally {
        for (const id of made) await deleted(request, admin, `${TEMPLATES}/${id}`);
        await drop(request, children);
        await drop(request, parents);
      }
    });

    test("another tenant's document is 404", async ({ request }) => {
      const other = need(tenantB, 'TENANT_B_BASE_URL and TENANT_B_TOKEN are not set');
      const record = await invoice(request);
      const document = await generated(request, admin, { template: keyOf(base), collection: inv().name, record: record.id });
      expectError(await call(request, other, 'GET', `${DOCUMENTS}/${document.id}`), 404, 'NOT_FOUND');
      expectError(await call(request, other, 'GET', `${DOCUMENTS}/${document.id}/pages/1`), 404, 'NOT_FOUND');
    });

    test('a viewer page is a PNG image, and a page past the kept ones is 404', async ({ request }) => {
      const record = await invoice(request);
      const document = await generated(request, admin, { template: keyOf(base), collection: inv().name, record: record.id });
      const kept = Number(document.attributes.viewerPages);
      expect(kept).toBeGreaterThanOrEqual(1);
      const page = await call(request, admin, 'GET', `${DOCUMENTS}/${document.id}/pages/1`);
      expect(page.status, show(page)).toBe(200);
      const resource = resourceOf(page);
      expect(resource.type).toBe('document-pages');
      expect(resource.attributes.number).toBe(1);
      expect(isPngDataUri(resource.attributes.image)).toBe(true);
      expectError(await call(request, admin, 'GET', `${DOCUMENTS}/${document.id}/pages/${kept + 1}`), 404, 'NOT_FOUND');
    });

    test('a document cannot be changed', async ({ request }) => {
      const record = await invoice(request);
      const document = await generated(request, admin, { template: keyOf(base), collection: inv().name, record: record.id });
      const patched = await call(request, admin, 'PATCH', `${DOCUMENTS}/${document.id}`, {
        data: { type: 'documents', id: document.id, attributes: { name: 'changed.pdf' } },
      });
      expectError(patched, 403, 'DOCUMENT_IMMUTABLE');
      const read = await call(request, admin, 'GET', `${DOCUMENTS}/${document.id}`);
      expect(resourceOf(read).attributes.name).toBe(document.attributes.name);
    });
  });

  test.describe('delete', () => {
    test('delete needs DELETE_DOCUMENTS', async ({ request }) => {
      const asMember = need(member, 'MEMBER_TOKEN is not set');
      await withCollection(request, [{ name: 'title', type: 'STRING' }], async (editable, templateOn) => {
        // The member may read and edit the record, so only DELETE_DOCUMENTS is missing.
        await grantMember(request, editable, { canEdit: true });
        const own = await templateOn([paragraph(field('title'))]);
        const record = await postRecord(request, admin, editable, { title: 'the member may edit me' });
        const edited = await call(request, asMember, 'PATCH', `/api/${editable.name}/${record.id}`, {
          data: { type: editable.name, id: record.id, attributes: { title: 'edited by the member' } },
        });
        expect(edited.status, show(edited)).toBe(200);
        const document = await generated(request, admin, { template: keyOf(own), collection: editable.name, record: record.id });
        const path = `${DOCUMENTS}/${document.id}`;
        await expect.poll(async () => (await call(request, asMember, 'GET', path)).status, { timeout: 15_000 }).toBe(200);
        expectError(await call(request, asMember, 'DELETE', path), 403, 'FORBIDDEN');
        expect((await call(request, admin, 'DELETE', path)).status).toBe(204);
        expectError(await call(request, admin, 'GET', path), 404, 'NOT_FOUND');
      });
    });

    test('deleting the record deletes its documents', async ({ request }) => {
      // Black-box, a missing cascade also answers 404 (C24's record decision); the rows, the usage
      // and `document.deleted` are kn_core::documents::it::a_record_delete_deletes_its_documents.
      const record = await invoice(request);
      const document = await generated(request, admin, { template: keyOf(base), collection: inv().name, record: record.id });
      const removed = await call(request, admin, 'DELETE', `/api/${inv().name}/${record.id}`);
      expect(removed.status, show(removed)).toBe(204);
      expectError(await call(request, admin, 'GET', `${DOCUMENTS}/${document.id}`), 404, 'NOT_FOUND');
    });
  });

  test.describe('flows', () => {
    const generateStep = (templateKey: string): Record<string, unknown> => ({
      startAt: 'Generate',
      states: {
        Generate: {
          type: 'task',
          tool: 'document.generate',
          parameters: { template: templateKey, 'record.$': '$.input.record' },
          resultPath: '$.result',
          end: true,
        },
      },
    });

    test("a flow step generates the document as the run's identity", async ({ request }) => {
      test.setTimeout(120_000);
      const record = await invoice(request);
      const flow = await createFlow(request, admin, { definition: generateStep(keyOf(base)) });
      flows.push(flow.id);
      const run = await finishedRun(request, admin, await launched(request, admin, flow.id, { record: record.id }));
      expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
      const result = outputOf(run).result as Record<string, unknown> | undefined;
      expect(result).toMatchObject({ template: keyOf(base) });
      expect(result, 'run state carries no file hash').not.toHaveProperty('sha256');
      const id = String(result?.id);
      const document = await call(request, admin, 'GET', `${DOCUMENTS}/${id}`);
      expect(document.status, show(document)).toBe(200);
      expect(resourceOf(document).attributes).toMatchObject({ generatedVia: 'flow', record: record.id });
      expect(resourceOf(document).attributes.generatedBy).toMatchObject({ id: (await me(request, admin)).id });
    });

    test('a hidden field raises Document.FieldHidden in the run', async ({ request }) => {
      test.setTimeout(180_000);
      const asMember = need(member, 'MEMBER_TOKEN is not set');
      await letMemberRead(request);
      const withSecret = await template(request, [paragraph(field('secret'))]);
      const probe = await invoice(request);
      const record = await invoice(request);
      const flow = await createFlow(request, admin, { definition: generateStep(keyOf(withSecret)) });
      flows.push(flow.id);
      const done = await whileHidden(request, 'secret', async () => {
        // The grant reaches the pod first: the member's own generation is refused.
        await expect
          .poll(
            async () =>
              (await generate(request, asMember, { template: keyOf(withSecret), collection: inv().name, record: probe.id })).status,
            { timeout: 15_000 },
          )
          .toBe(422);
        const job = await createScheduledJob(request, admin, {
          jobType: 'flow.run',
          parameters: { flow: flow.attributes.name, input: { record: record.id } },
          cron: '17 3 * * *',
          active: false,
          runAs: String((await me(request, asMember)).attributes.email),
        });
        jobs.push(job.id);
        const queued = await runNow(request, admin, job.id);
        expect(queued.status, show(queued)).toBe(201);
        const jobRun = await finishedJobRun(request, admin, resourceOf(queued).id);
        const flowRuns = await call(request, admin, 'GET', `/api/flow-runs?filter[jobRun]=${jobRun.id}`);
        const [flowRun] = resourcesOf(flowRuns);
        expect(flowRun, show(flowRuns)).toBeDefined();
        return finishedRun(request, admin, flowRun.id);
      });
      expect(done.attributes).toMatchObject({ status: 'FAILED', actorSource: 'RUN_AS' });
      expect(errorNameOf(done)).toBe('Document.FieldHidden');
      expect(await documentIds(request, admin, inv(), record.id)).toEqual([]);
    });

    test('a template whose collection flows may not read is refused at save', async ({ request }) => {
      await withCollection(request, [{ name: 'title', type: 'STRING' }], async (closedToFlows, templateOn) => {
        const lowered = await call(request, admin, 'PATCH', `/api/collections/${closedToFlows.id}`, {
          data: { type: 'collections', id: closedToFlows.id, attributes: { flowAccess: 'none' } },
        });
        expect(lowered.status, show(lowered)).toBe(200);
        const own = await templateOn([paragraph(field('title'))]);
        const saved = await postFlow(request, admin, { definition: generateStep(keyOf(own)) });
        // A wrong build's flow would hold the template: delete it before the collection goes.
        if (saved.status === 201) await deleted(request, admin, `/api/flows/${resourceOf(saved).id}`);
        expectError(saved, 422, 'FLOW_PARAMETERS_INVALID', STEP_TEMPLATE);
      });
    });
  });
});
