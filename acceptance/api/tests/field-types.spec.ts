/**
 * P2.05 — the extended field types and tenant field types (spec R9, C1–C9; the Catalog entry,
 * Value, Companion and Tenant field types contracts).
 *
 * Kelta Next suite. Status (2026-11-02): every case passed on a local p2/05 stack (../README.md →
 * slice p2/05). Every case waits for p2/05 (`forSlice('p2/05')`, ../support/slices.ts). Environment: see ../support/collections.ts.
 */
import { expect, test } from '@playwright/test';
import type { RecordAccess } from '../../support/owned-record-access';
import {
  call,
  createUserCollection,
  deleteCollection,
  errorAt,
  errorsOf,
  patch,
  postField,
  postRecord,
  resourceOf,
  resourcesOf,
  show,
  tenantA,
  type UserCollection,
} from '../support/collections';
import {
  customKey,
  deleteFieldType,
  errorsWith,
  expectTypeError,
  fieldTypeRow,
  patchFieldType,
  postFieldType,
  readAttributes,
} from '../support/field-types';
import { forSlice } from '../support/slices';

/** The entries this slice adds (spec → Catalog entry contract). */
const ENTRIES: ReadonlyArray<{ key: string; storageType: string; renderer: string; alias: string | null }> = [
  { key: 'CURRENCY', storageType: 'decimal', renderer: 'currency', alias: 'currency' },
  { key: 'PERCENT', storageType: 'decimal', renderer: 'percent', alias: 'percent' },
  { key: 'PHONE', storageType: 'string', renderer: 'phone', alias: 'phone' },
  { key: 'EMAIL', storageType: 'string', renderer: 'email', alias: 'email' },
  { key: 'URL', storageType: 'string', renderer: 'url', alias: 'url' },
  { key: 'RICH_TEXT', storageType: 'json', renderer: 'rich_text', alias: 'rich_text' },
  { key: 'EXTERNAL_ID', storageType: 'string', renderer: 'text', alias: 'external_id' },
  { key: 'ARRAY', storageType: 'json', renderer: 'json', alias: null },
  { key: 'GEOLOCATION', storageType: 'json', renderer: 'geolocation', alias: 'geolocation' },
];

test.describe('P2.05 field types', forSlice('p2/05'), () => {

  const made: UserCollection[] = [];
  const types: string[] = [];

  test.afterEach(async ({ request }) => {
    for (const collection of made.reverse()) {
      await deleteCollection(request, tenantA, collection);
    }
    made.length = 0;
    for (const id of types.reverse()) {
      await deleteFieldType(request, tenantA, id);
    }
    types.length = 0;
  });

  async function collection(
    request: Parameters<typeof createUserCollection>[0],
    fields: Parameters<typeof createUserCollection>[2] = [],
    recordAccess?: RecordAccess,
  ): Promise<UserCollection> {
    const created = await createUserCollection(request, tenantA, fields, {}, {recordAccess, deferRecordRouteUntilAuthorized: recordAccess === undefined});
    made.push(created);
    return created;
  }

  /** Creates a record, asserting 201; returns its id. */
  async function record(
    request: Parameters<typeof createUserCollection>[0],
    owner: UserCollection,
    attributes: Record<string, unknown>,
  ): Promise<string> {
    const created = await postRecord(request, tenantA, owner.name, attributes);
    expect(created.status, show(created)).toBe(201);
    return resourceOf(created).id;
  }

  test('the catalog serves the new entries with their storage, companions and type rules', async ({ request }) => {
    for (const entry of ENTRIES) {
      const row = await fieldTypeRow(request, tenantA, entry.key);
      expect(row, entry.key).not.toBeNull();
      expect(row?.attributes.storageType, entry.key).toBe(entry.storageType);
      expect(row?.attributes.renderer, entry.key).toBe(entry.renderer);
      expect(row?.attributes.active, entry.key).toBe(true);
    }
    const currency = await fieldTypeRow(request, tenantA, 'CURRENCY');
    expect(currency?.attributes.storageConfig).toEqual({ precision: 18, scale: 2 });
    expect(currency?.attributes.companions).toEqual([
      { suffix: 'currency_code', displayName: 'Currency Code', storageType: 'string', validation: { pattern: '^([A-Z]{3})?$' } },
    ]);
    expect((await fieldTypeRow(request, tenantA, 'EXTERNAL_ID'))?.attributes.unique).toBe(true);
    expect((await fieldTypeRow(request, tenantA, 'EMAIL'))?.attributes.validation).toEqual({
      maxLength: 320,
      pattern: '^([^@\\s]+@[^@\\s]+\\.[^@\\s]+)?$',
    });
    expect((await fieldTypeRow(request, tenantA, 'ARRAY'))?.attributes.schema).toEqual({ type: 'array' });
    for (const absent of ['ENCRYPTED', 'VECTOR']) {
      expect(await fieldTypeRow(request, tenantA, absent), `${absent} is not in the catalog (spec §4, Q1)`).toBeNull();
    }
  });

  test('the lowercase names create fields of the new keys', async ({ request }) => {
    const owner = await collection(request);
    let n = 0;
    for (const entry of ENTRIES) {
      if (entry.alias === null) {
        continue;
      }
      n += 1;
      const added = await postField(request, tenantA, owner.id, { name: `f${n}`, type: entry.alias });
      expect(added.status, `${entry.alias}: ${show(added)}`).toBe(201);
      expect(resourceOf(added).attributes.fieldType, entry.alias).toBe(entry.key);
    }
    const array = await postField(request, tenantA, owner.id, { name: 'list', type: 'array' });
    expect(resourceOf(array).attributes.fieldType, 'lowercase array stays JSON (spec 03 R24)').toBe('JSON');
  });

  test("type rules apply under the field's own rules", async ({ request }) => {
    const owner = await collection(request, [
      { name: 'short', type: 'EMAIL', constraints: { maxLength: 12 } },
      { name: 'loose', type: 'EMAIL', constraints: { pattern: '.*' } },
    ], {canRead: true, canCreate: true});
    const long = await postRecord(request, tenantA, owner.name, { short: 'someone@example.test' });
    expect(long.status, show(long)).toBe(400);
    expect(errorAt(long, 'short', 'maxLength').detail).toBe('Length must be <= 12');

    expectTypeError(await postRecord(request, tenantA, owner.name, { loose: 'not-an-email' }), '/data/attributes/loose', 'EMAIL');
    await record(request, owner, { short: 'a@b.test', loose: 'someone@example.test' });
  });

  test("values that do not fit answer 400 type, never the database's error", async ({ request }) => {
    const owner = await collection(request, [
      { name: 'amount', type: 'CURRENCY' },
      { name: 'share', type: 'PERCENT' },
      { name: 'phone', type: 'PHONE' },
      { name: 'mail', type: 'EMAIL' },
      { name: 'site', type: 'URL' },
      { name: 'ext', type: 'EXTERNAL_ID' },
    ], {canRead: true, canCreate: true});
    const cases: ReadonlyArray<readonly [string, unknown, string]> = [
      ['amount', 1e17, 'CURRENCY'],
      ['amount', '12345678901234567', 'CURRENCY'],
      ['share', 12345, 'PERCENT'],
      ['phone', '1'.repeat(41), 'PHONE'],
      ['mail', `${'a'.repeat(310)}@example.test`, 'EMAIL'],
      ['site', `https://example.test/${'a'.repeat(2030)}`, 'URL'],
      ['ext', 'x'.repeat(256), 'EXTERNAL_ID'],
    ];
    for (const [field, value, key] of cases) {
      expectTypeError(await postRecord(request, tenantA, owner.name, { [field]: value }), `/data/attributes/${field}`, key);
    }
    // The largest values that fit; a string carries all 18 digits (spec D9).
    const edge = await record(request, owner, { amount: '9999999999999999.99', share: 9999.9999, ext: 'x'.repeat(255) });
    const read = await readAttributes(request, tenantA, owner.name, edge);
    expect(read.share).toBe(9999.9999);
    expect(read.ext).toBe('x'.repeat(255));
  });

  test('the currency code is written when sent alone, on create and on PATCH', async ({ request }) => {
    const owner = await collection(request, [{ name: 'amount', type: 'CURRENCY' }], {canRead: true, canCreate: true, canEdit: true});
    const codeOnly = await record(request, owner, { amount_currency_code: 'GBP' });
    expect(await readAttributes(request, tenantA, owner.name, codeOnly)).toMatchObject({
      amount: null,
      amount_currency_code: 'GBP',
    });

    const id = await record(request, owner, { amount: 7, amount_currency_code: 'USD' });
    const changed = await patch(request, tenantA, owner.name, id, { amount_currency_code: 'EUR' });
    expect(changed.status, show(changed)).toBe(200);
    expect(await readAttributes(request, tenantA, owner.name, id)).toMatchObject({ amount: 7, amount_currency_code: 'EUR' });

    const cleared = await patch(request, tenantA, owner.name, id, { amount: null });
    expect(cleared.status, show(cleared)).toBe(200);
    expect(await readAttributes(request, tenantA, owner.name, id), 'clearing the amount keeps the code').toMatchObject({
      amount: null,
      amount_currency_code: 'EUR',
    });
  });

  test('the currency code is three capital letters or empty', async ({ request }) => {
    const owner = await collection(request, [{ name: 'amount', type: 'CURRENCY' }], {canRead: true, canCreate: true});
    for (const code of ['eur', 'EURO', 12, true]) {
      expectTypeError(
        await postRecord(request, tenantA, owner.name, { amount: 1, amount_currency_code: code }),
        '/data/attributes/amount_currency_code',
        'CURRENCY.currency_code',
      );
    }
    const empty = await record(request, owner, { amount: 1, amount_currency_code: '' });
    expect((await readAttributes(request, tenantA, owner.name, empty)).amount_currency_code).toBe('');
  });

  test('the currency code filters, sorts and travels with its field in sparse fieldsets', async ({ request }) => {
    const owner = await collection(request, [
      { name: 'amount', type: 'CURRENCY' },
      { name: 'label', type: 'STRING' },
    ], {canRead: true, canCreate: true});
    await record(request, owner, { amount: 1, amount_currency_code: 'USD', label: 'a' });
    await record(request, owner, { amount: 2, amount_currency_code: 'EUR', label: 'b' });

    const filtered = await call(request, tenantA, 'GET', `/api/${owner.name}?filter[amount_currency_code][eq]=EUR`);
    expect(filtered.status, show(filtered)).toBe(200);
    expect(resourcesOf(filtered).map((r) => r.attributes.label)).toEqual(['b']);

    const sorted = await call(request, tenantA, 'GET', `/api/${owner.name}?sort=amount_currency_code`);
    expect(sorted.status, show(sorted)).toBe(200);
    expect(resourcesOf(sorted).map((r) => r.attributes.amount_currency_code)).toEqual(['EUR', 'USD']);

    const withField = await call(request, tenantA, 'GET', `/api/${owner.name}?fields[${owner.name}]=amount&sort=amount`);
    expect(withField.status, show(withField)).toBe(200);
    const first = resourcesOf(withField)[0].attributes;
    expect(first.amount_currency_code, 'the code travels with its field').toBe('USD');
    expect(first.label, 'other attributes are left out').toBeUndefined();

    const alone = await call(request, tenantA, 'GET', `/api/${owner.name}?fields[${owner.name}]=amount_currency_code`);
    expect(alone.status, show(alone)).toBe(200);
    expect(resourcesOf(alone)[0].attributes.amount, 'the code alone leaves the amount out').toBeUndefined();
  });

  test('GEOLOCATION checks its range and members', async ({ request }) => {
    const owner = await collection(request, [{ name: 'geo', type: 'GEOLOCATION' }], {canRead: true, canCreate: true});
    for (const geo of [
      { latitude: 90.5, longitude: 0 },
      { latitude: 0, longitude: -180.5 },
      { lat: 52.1, lng: 4.3 },
      { latitude: 52.1 },
      { latitude: 52.1, longitude: 4.3, altitude: 3 },
      { latitude: '52.1', longitude: 4.3 },
      [52.1, 4.3],
    ]) {
      expectTypeError(await postRecord(request, tenantA, owner.name, { geo }), '/data/attributes/geo', 'GEOLOCATION');
    }
    const corner = await record(request, owner, { geo: { latitude: -90, longitude: 180 } });
    expect((await readAttributes(request, tenantA, owner.name, corner)).geo).toEqual({ latitude: -90, longitude: 180 });
  });

  test('a GEOLOCATION record serves no longitude attribute', async ({ request }) => {
    const owner = await collection(request, [{ name: 'geo', type: 'GEOLOCATION' }], {canRead: true, canCreate: true});
    const unset = await record(request, owner, {});
    const set = await record(request, owner, { geo: { latitude: 1, longitude: 2 } });
    for (const id of [unset, set]) {
      const attributes = await readAttributes(request, tenantA, owner.name, id);
      expect(Object.keys(attributes)).toContain('geo');
      expect(Object.keys(attributes)).not.toContain('geo_longitude');
      expect(Object.keys(attributes)).not.toContain('geo_latitude');
    }
    const sparse = await call(request, tenantA, 'GET', `/api/${owner.name}?fields[${owner.name}]=geo&filter[geo][isnull]=false`);
    expect(sparse.status, show(sparse)).toBe(200);
    expect(resourcesOf(sparse)[0].attributes.geo, 'a sparse fieldset keeps the whole object').toEqual({ latitude: 1, longitude: 2 });
  });

  /** A rich-text.v1 document of one paragraph. */
  function paragraph(...children: Array<Record<string, unknown>>): Record<string, unknown> {
    return { type: 'doc', version: 1, children: [{ type: 'paragraph', children }] };
  }

  test('rich_text serves a document', async ({ request }) => {
    // Kn-dev spec ops/ui-portability R25–R27, Q2.
    const owner = await collection(request, [{ name: 'notes', type: 'RICH_TEXT' }], { canRead: true, canCreate: true });
    const written = {
      type: 'doc',
      version: 1,
      children: [
        { type: 'heading', level: 2, children: [{ type: 'text', text: 'Plan' }] },
        { type: 'paragraph', children: [
          { type: 'text', text: 'a', marks: ['italic', 'bold'] },
          { type: 'text', text: 'b', marks: ['bold', 'italic'] },
          { type: 'text', text: '' },
          { type: 'break' },
          { type: 'link', href: 'mailto:someone@example.test', children: [{ type: 'text', text: 'mail' }] },
        ] },
        { type: 'list', ordered: true, items: [{ children: [{ type: 'paragraph', children: [{ type: 'text', text: 'one' }] }] }] },
        { type: 'quote', children: [{ type: 'paragraph', children: [{ type: 'text', text: 'q', marks: ['code'] }] }] },
        { type: 'paragraph', children: [] },
      ],
    };
    const read = await readAttributes(request, tenantA, owner.name, await record(request, owner, { notes: written }));
    expect(read.notes, 'served in canonical form').toEqual({
      type: 'doc',
      version: 1,
      children: [
        { type: 'heading', level: 2, children: [{ type: 'text', text: 'Plan' }] },
        { type: 'paragraph', children: [
          { type: 'text', text: 'ab', marks: ['bold', 'italic'] },
          { type: 'break' },
          { type: 'link', href: 'mailto:someone@example.test', children: [{ type: 'text', text: 'mail' }] },
        ] },
        { type: 'list', ordered: true, items: [{ children: [{ type: 'paragraph', children: [{ type: 'text', text: 'one' }] }] }] },
        { type: 'quote', children: [{ type: 'paragraph', children: [{ type: 'text', text: 'q', marks: ['code'] }] }] },
      ],
    });
    const empty = await readAttributes(request, tenantA, owner.name, await record(request, owner, { notes: null }));
    expect(empty.notes).toBeNull();
    const nulls = await call(request, tenantA, 'GET', `/api/${owner.name}?filter[notes][isnull]=true`);
    expect(nulls.status, show(nulls)).toBe(200);
    expect(resourcesOf(nulls).length, show(nulls)).toBe(1);
    const equal = await call(request, tenantA, 'GET', `/api/${owner.name}?filter[notes][eq]=Plan`);
    expect(equal.status, `only isnull filters a RICH_TEXT field (Q2): ${show(equal)}`).toBe(400);
  });

  test('rich_text accepts an HTML string and serves its document', async ({ request }) => {
    // R27, R28
    const owner = await collection(request, [{ name: 'notes', type: 'RICH_TEXT' }], { canRead: true, canCreate: true, canEdit: true });
    const id = await record(request, owner, { notes: '<h2>Plan</h2><ul><li>one</li><li><i>two</i></li></ul>' });
    expect((await readAttributes(request, tenantA, owner.name, id)).notes).toEqual({
      type: 'doc',
      version: 1,
      children: [
        { type: 'heading', level: 2, children: [{ type: 'text', text: 'Plan' }] },
        { type: 'list', ordered: false, items: [
          { children: [{ type: 'paragraph', children: [{ type: 'text', text: 'one' }] }] },
          { children: [{ type: 'paragraph', children: [{ type: 'text', text: 'two', marks: ['italic'] }] }] },
        ] },
      ],
    });
    const patched = await patch(request, tenantA, owner.name, id, { notes: 'plain <b>bold</b>' });
    expect(patched.status, show(patched)).toBe(200);
    expect(resourceOf(patched).attributes.notes).toEqual(paragraph({ type: 'text', text: 'plain ' }, { type: 'text', text: 'bold', marks: ['bold'] }));
  });

  test('rich_text refuses a javascript: href with 400 at its pointer', async ({ request }) => {
    // R25, R27: a refused document answers at its own pointer, with the type title and detail.
    const owner = await collection(request, [{ name: 'notes', type: 'RICH_TEXT' }], { canRead: true, canCreate: true });
    const link = (href: string) => paragraph({ type: 'link', href, children: [{ type: 'text', text: 'x' }] });
    for (const href of ['javascript:alert(1)', 'JAVASCRIPT:alert(1)', 'data:text/html,x', 'https://user@example.test/', 'http://']) {
      expectTypeError(
        await postRecord(request, tenantA, owner.name, { notes: link(href) }),
        '/data/attributes/notes/children/0/children/0/href',
        'RICH_TEXT',
      );
    }
    expectTypeError(
      await postRecord(request, tenantA, owner.name, { notes: { type: 'doc', version: 2, children: [] } }),
      '/data/attributes/notes/version',
      'RICH_TEXT',
    );
    expectTypeError(await postRecord(request, tenantA, owner.name, { notes: 3 }), '/data/attributes/notes', 'RICH_TEXT');
  });

  test('rich_text over the size limit answers maxLength', async ({ request }) => {
    // R27: records.rich-text.max-bytes, seeded 262144, bounds the serialized document.
    const owner = await collection(request, [{ name: 'notes', type: 'RICH_TEXT' }], { canRead: true, canCreate: true });
    const over = await postRecord(request, tenantA, owner.name, { notes: paragraph({ type: 'text', text: 'a'.repeat(262_144) }) });
    expect(over.status, show(over)).toBe(400);
    expect(errorAt(over, 'notes', 'maxLength')).toBeDefined();
    const html = await postRecord(request, tenantA, owner.name, { notes: `<p>${'b'.repeat(262_144)}</p>` });
    expect(errorAt(html, 'notes', 'maxLength'), 'an HTML string is measured as its document').toBeDefined();
    await record(request, owner, { notes: paragraph({ type: 'text', text: 'c'.repeat(200_000) }) });
  });

  test('rich_text import drops script and keeps text', async ({ request }) => {
    // R28: the importer keeps the subset only and never fails on markup.
    const owner = await collection(request, [{ name: 'notes', type: 'RICH_TEXT' }], { canRead: true, canCreate: true });
    const html =
      '<p onclick="steal()">Hi <script>alert(1)</script><style>p{}</style><img src=x onerror="steal()">' +
      '<a href="javascript:steal()">there</a> <span style="color:red">you</span><iframe src="https://example.test"></iframe></p>';
    const read = await readAttributes(request, tenantA, owner.name, await record(request, owner, { notes: html }));
    expect(read.notes).toEqual(paragraph({ type: 'text', text: 'Hi there you' }));
    expect(JSON.stringify(read.notes)).not.toMatch(/script|steal|onclick|style|iframe/);
  });

  test('ARRAY filters use the JSON operators', async ({ request }) => {
    const owner = await collection(request, [{ name: 'tags', type: 'ARRAY' }], {canRead: true, canCreate: true});
    await record(request, owner, { tags: ['one', 'two'] });
    await record(request, owner, { tags: ['three'] });
    const contains = await call(request, tenantA, 'GET', `/api/${owner.name}?filter[tags][contains]=two`);
    expect(contains.status, show(contains)).toBe(200);
    expect(resourcesOf(contains).map((r) => r.attributes.tags)).toEqual([['one', 'two']]);
    const ordered = await call(request, tenantA, 'GET', `/api/${owner.name}?filter[tags][gt]=a`);
    expect(ordered.status, show(ordered)).toBe(400);
    // Spec p2/40 C15: a query error names its parameter; the field is meta.field.
    const invalid = errorsOf(ordered).find((error) => error.code === 'INVALID_QUERY');
    expect(invalid?.source, show(ordered)).toEqual({ parameter: 'filter[tags][gt]' });
    expect(invalid?.meta?.field, show(ordered)).toBe('tags');
    expect(invalid?.detail).toBe("operator 'gt' does not apply to field 'tags' of type ARRAY");
  });

  test('a column that clashes with a companion column is refused', async ({ request }) => {
    const owner = await collection(request, [{ name: 'amount', type: 'CURRENCY' }, { name: 'price_currency_code', type: 'STRING' }]);
    const after = await postField(request, tenantA, owner.id, { name: 'amountCurrencyCode', type: 'STRING' });
    expect(after.status, show(after)).toBe(400);
    expect(errorAt(after, 'name', 'COLUMN_NAME_CONFLICT').detail).toBe(
      "Field 'amountCurrencyCode' would use column 'amount_currency_code', which field 'amount' already uses; choose another name",
    );
    const before = await postField(request, tenantA, owner.id, { name: 'price', type: 'CURRENCY' });
    expect(before.status, show(before)).toBe(400);
    expect(errorAt(before, 'name', 'COLUMN_NAME_CONFLICT').detail).toBe(
      "Field 'price' would use column 'price_currency_code', which field 'price_currency_code' already uses; choose another name",
    );
  });

  test('core entries are read-only', async ({ request }) => {
    const email = await fieldTypeRow(request, tenantA, 'EMAIL');
    expect(email).not.toBeNull();
    const id = email?.id ?? '';
    const changed = await patchFieldType(request, tenantA, id, { displayName: 'Mail' });
    expect(errorsWith(changed, 403).map((e) => [e.code, e.detail])).toEqual([
      ['FORBIDDEN', "Field type 'EMAIL' comes from core and cannot be changed"],
    ]);
    const deleted = await deleteFieldType(request, tenantA, id);
    expect(deleted.status, show(deleted)).toBe(403);
    expect((await fieldTypeRow(request, tenantA, 'EMAIL'))?.attributes.displayName).toBe(email?.attributes.displayName);
  });

  test('a tenant field type works end to end', async ({ request }) => {
    const iban = customKey('IBAN');
    const created = await postFieldType(request, tenantA, {
      key: iban,
      displayName: 'IBAN',
      storageType: 'string',
      validation: { maxLength: 34, pattern: '^[A-Z]{2}[0-9]{2}[A-Z0-9]{10,30}$' },
      renderer: 'text',
      search: 'exact',
    });
    expect(created.status, show(created)).toBe(201);
    types.push(resourceOf(created).id);

    const quantity = customKey('QTY');
    const measured = await postFieldType(request, tenantA, {
      key: quantity,
      displayName: 'Quantity',
      storageType: 'decimal',
      storageConfig: { precision: 12, scale: 3 },
      companions: [{ suffix: 'unit', displayName: 'Unit', storageType: 'string', validation: { maxLength: 10 } }],
      renderer: 'number',
    });
    expect(measured.status, show(measured)).toBe(201);
    types.push(resourceOf(measured).id);

    const owner = await collection(request, [
      { name: 'account', type: iban },
      { name: 'weight', type: quantity },
    ], {canRead: true, canCreate: true});
    const id = await record(request, owner, { account: 'NL91ABNA0417164300', weight: '1.23456', weight_unit: 'kg' });
    expect(await readAttributes(request, tenantA, owner.name, id)).toMatchObject({
      account: 'NL91ABNA0417164300',
      weight: 1.235,
      weight_unit: 'kg',
    });
    expectTypeError(await postRecord(request, tenantA, owner.name, { account: 'not an iban' }), '/data/attributes/account', iban);
    expectTypeError(
      await postRecord(request, tenantA, owner.name, { weight_unit: 'kilograms!!' }),
      '/data/attributes/weight_unit',
      `${quantity}.unit`,
    );
  });

  test('a tenant key starts with CUSTOM_ and is not taken', async ({ request }) => {
    const plain = await postFieldType(request, tenantA, { key: 'IBAN', displayName: 'IBAN', storageType: 'string' });
    expect(plain.status, show(plain)).toBe(400);
    expect(errorAt(plain, 'key', 'VALIDATION_FAILED').detail).toBe("A tenant field type's key starts with CUSTOM_");

    const key = customKey('TWICE');
    const first = await postFieldType(request, tenantA, { key, displayName: 'Once', storageType: 'string' });
    expect(first.status, show(first)).toBe(201);
    types.push(resourceOf(first).id);
    const second = await postFieldType(request, tenantA, { key, displayName: 'Twice', storageType: 'string' });
    expect(second.status, show(second)).toBe(400);
    errorAt(second, 'key', 'unique');
  });

  test('a tenant entry refuses aliases, relationships and server-only storage', async ({ request }) => {
    const base = { displayName: 'Refused', storageType: 'string' };
    const cases: ReadonlyArray<readonly [string, Record<string, unknown>]> = [
      ['aliases', { ...base, aliases: ['refused'] }],
      ['relationship', { ...base, storageType: 'reference', relationship: 'LOOKUP' }],
      ['masking', { ...base, masking: { type: 'FULL' } }],
    ];
    for (const [attribute, attributes] of cases) {
      const refused = await postFieldType(request, tenantA, { key: customKey('NO'), ...attributes });
      expect(refused.status, `${attribute}: ${show(refused)}`).toBe(400);
      expect(errorAt(refused, attribute, 'VALIDATION_FAILED').detail).toBe(`'${attribute}' cannot be set on a tenant field type`);
    }
    for (const storageType of ['reference', 'bytes', 'vector']) {
      const refused = await postFieldType(request, tenantA, { key: customKey('NO'), displayName: 'Refused', storageType });
      expect(refused.status, `${storageType}: ${show(refused)}`).toBe(400);
      errorAt(refused, 'storageType', 'VALIDATION_FAILED');
    }
    const schemaOnString = await postFieldType(request, tenantA, { key: customKey('NO'), ...base, schema: { type: 'string' } });
    expect(schemaOnString.status, show(schemaOnString)).toBe(400);
    errorAt(schemaOnString, 'schema', 'VALIDATION_FAILED');
  });

  test('storage attributes of a tenant entry cannot change', async ({ request }) => {
    const created = await postFieldType(request, tenantA, {
      key: customKey('FIXED'),
      displayName: 'Fixed',
      storageType: 'string',
      validation: { maxLength: 5 },
    });
    expect(created.status, show(created)).toBe(201);
    const id = resourceOf(created).id;
    types.push(id);
    for (const attributes of [
      { storageType: 'text' },
      { storageConfig: { maxLength: 9 } },
      { unique: true },
      { companions: [{ suffix: 'x', displayName: 'X', storageType: 'string' }] },
    ]) {
      const refused = await patchFieldType(request, tenantA, id, attributes);
      expect(refused.status, `${JSON.stringify(attributes)}: ${show(refused)}`).toBe(400);
      errorAt(refused, Object.keys(attributes)[0], 'immutable');
    }
    const relaxed = await patchFieldType(request, tenantA, id, { validation: { maxLength: 8 }, displayName: 'Relaxed' });
    expect(relaxed.status, show(relaxed)).toBe(200);
  });

  test('a field type in use cannot be deleted', async ({ request }) => {
    const created = await postFieldType(request, tenantA, { key: customKey('USED'), displayName: 'Used', storageType: 'string' });
    expect(created.status, show(created)).toBe(201);
    const type = resourceOf(created);
    types.push(type.id);
    const owner = await collection(request, [{ name: 'code', type: String(type.attributes.key) }]);
    const refused = await deleteFieldType(request, tenantA, type.id);
    const [error] = errorsWith(refused, 409);
    expect(error.code, show(refused)).toBe('IN_USE');
    // kn-dev spec p2/08 G2: the dependency graph is the one source of "in use" (spec 05 D8).
    expect(error.detail, show(refused)).toBe(
      `field-types '${String(type.attributes.key)}' is used by fields '${owner.name}.code'; change or delete them first`,
    );
    expect(error.meta?.dependants, show(refused)).toEqual([{ type: 'fields', key: `${owner.name}.code`, path: '/fieldType' }]);
    expect(error.meta?.dependantCount, show(refused)).toBe(1);
  });

  test('an inactive field type takes no new field', async ({ request }) => {
    const created = await postFieldType(request, tenantA, { key: customKey('OLD'), displayName: 'Old', storageType: 'string' });
    expect(created.status, show(created)).toBe(201);
    const type = resourceOf(created);
    types.push(type.id);
    const key = String(type.attributes.key);
    const owner = await collection(request, [{ name: 'before', type: key }], {canRead: true, canCreate: true});
    const off = await patchFieldType(request, tenantA, type.id, { active: false });
    expect(off.status, show(off)).toBe(200);
    const refused = await postField(request, tenantA, owner.id, { name: 'after', type: key });
    expect(refused.status, show(refused)).toBe(400);
    expect(errorAt(refused, 'fieldType', 'VALIDATION_FAILED').detail).toBe(`Field type '${key}' is inactive`);
    await record(request, owner, { before: 'still works' });
  });
});
