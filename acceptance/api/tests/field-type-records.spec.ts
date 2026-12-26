/**
 * P2.05 — record CRUD with the extended field types and a composite unique key (kn-dev spec
 * p2/05 R1–R8, R10, R11): MONEY (as revised by P10/03), PERCENT, PHONE, EMAIL, URL, RICH_TEXT,
 * EXTERNAL_ID and ARRAY round-trip through a record; the type checks answer 400 type; a duplicate
 * EXTERNAL_ID or composite key answers 409 UNIQUE_VIOLATION.
 *
 * Kelta Next suite. The former `@contract` cases of kn-acceptance's
 * api/tests/extended-field-types.spec.ts, ported with Kelta Next's shape only (kn-dev spec
 * ops/acceptance-in-kn-dev.md §4): the composite key is the collection's `uniqueConstraints`
 * (spec p2/05 C10). Not ported: "GEOLOCATION round-trips its latitude and longitude"
 * (field-types.spec.ts › a GEOLOCATION record serves no longitude attribute covers it).
 *
 * Every describe takes `forSlice('p2/05')` (../support/slices.ts): tagged `@p2-05` and skipped
 * until the stack has built the slice; with every case skipped, the hooks do not run either. Each
 * describe makes its user collection `acc_p205…` and deletes it after. Environment: see
 * ../support/collections.ts.
 */
import { expect, test } from '@playwright/test';
import { createUserCollection, deleteCollection, tenantA, uniqueName, type UserCollection } from '../support/collections';
import { readAttributes, setUniqueConstraints } from '../support/field-types';
import {
  byPointer,
  createRecord,
  expectEntry,
  expectErrors,
  expectOneError,
  patchRecord,
  postRecord,
} from '../support/records';
import { forSlice } from '../support/slices';

const VALIDATION = { title: 'Validation Error' } as const;
const CONFLICT = { title: 'Conflict' } as const;

type Request = Parameters<typeof createUserCollection>[0];

/** Creates a record of `collection` with `attributes`, asserting 201; returns its id. */
async function create(request: Request, collection: string, attributes: Record<string, unknown>): Promise<string> {
  return (await createRecord(request, tenantA, collection, attributes)).id;
}

/** Creates a record of `collection` with `attributes`; returns the record read back. */
async function roundTrip(request: Request, collection: string, attributes: Record<string, unknown>): Promise<Record<string, unknown>> {
  return readAttributes(request, tenantA, collection, await create(request, collection, attributes));
}

test.describe('P2.05 extended field types on a record', forSlice('p2/05'), () => {
  let typed: UserCollection | null = null;

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(240_000);
    const context = await playwright.request.newContext();
    try {
      typed = await createUserCollection(context, tenantA, [
        { name: 'amount', type: 'MONEY' },
        { name: 'share', type: 'PERCENT' },
        { name: 'phone', type: 'PHONE' },
        { name: 'mail', type: 'EMAIL' },
        { name: 'site', type: 'URL' },
        { name: 'notes', type: 'RICH_TEXT' },
        { name: 'ext', type: 'EXTERNAL_ID' },
        { name: 'tags', type: 'ARRAY' },
        { name: 'geo', type: 'GEOLOCATION' },
      ], { name: uniqueName('acc_p205_types') }, {recordAccess: {canRead: true, canCreate: true, canEdit: true}});
    } finally {
      await context.dispose();
    }
  });

  test.afterAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      if (typed !== null) {
        await deleteCollection(context, tenantA, typed);
      }
    } finally {
      await context.dispose();
    }
  });

  function name(): string {
    if (typed === null) {
      throw new Error('fixture not created');
    }
    return typed.name;
  }

  test('MONEY stores exact currency amounts without rounding or a separate code', async ({ request }) => {
    // P10/03 supersedes P2.05's currency companion and rounding contract.
    const priced = await roundTrip(request, name(), { amount: { amount: '1234.570', currency: 'EUR' } });
    expect(priced.amount).toEqual({ amount: '1234.57', currency: 'EUR' });
    expect(priced.amount_currency_code).toBeUndefined();

    const overprecise = await postRecord(request, tenantA, name(), { amount: { amount: '1234.567', currency: 'EUR' } });
    expectOneError(overprecise, 400, { ...VALIDATION, code: 'moneyScale', pointer: '/data/attributes/amount/amount' });

    const negative = await roundTrip(request, name(), { amount: { amount: '-12.50', currency: 'USD' } });
    expect(negative.amount).toEqual({ amount: '-12.50', currency: 'USD' });
    expect(negative.amount_currency_code).toBeUndefined();
  });

  test('PERCENT stores 4 decimals', async ({ request }) => {
    // R3
    expect((await roundTrip(request, name(), { share: 12.5 })).share).toBe(12.5);
    expect((await roundTrip(request, name(), { share: '7.25' })).share, 'a numeric string is coerced').toBe(7.25);
    expect((await roundTrip(request, name(), { share: 12.34567 })).share, 'rounded to 4 decimals').toBe(12.3457);
  });

  test('PHONE, EMAIL, URL and EXTERNAL_ID round-trip as strings; RICH_TEXT serves its document', async ({ request }) => {
    // R4, R5; RICH_TEXT is a rich-text.v1 document (kn-dev spec ops/ui-portability R27, R28)
    const values = {
      phone: '+1 (555) 010-0199 ext 7',
      mail: 'first.last+tag@example.test',
      site: 'https://example.test/a/b?c=d#e',
      ext: uniqueName('EXT'),
    };
    const html = '<p>Hello <b>there</b> &amp; <a href="https://example.test">welcome</a></p>';
    const read = await roundTrip(request, name(), { ...values, notes: html });
    for (const [field, value] of Object.entries(values)) {
      expect(read[field], field).toBe(value);
    }
    expect(read.notes, 'HTML is imported into its document').toEqual({
      type: 'doc',
      version: 1,
      children: [{
        type: 'paragraph',
        children: [
          { type: 'text', text: 'Hello ' },
          { type: 'text', text: 'there', marks: ['bold'] },
          { type: 'text', text: ' & ' },
          { type: 'link', href: 'https://example.test', children: [{ type: 'text', text: 'welcome' }] },
        ],
      }],
    });
    const ftp = await roundTrip(request, name(), { site: 'ftp://files.example.test/x' });
    expect(ftp.site, 'ftp:// is a URL').toBe('ftp://files.example.test/x');
  });

  test('empty PHONE, EMAIL and URL values are accepted', async ({ request }) => {
    // R4
    const read = await roundTrip(request, name(), { phone: '', mail: '', site: '' });
    expect([read.phone, read.mail, read.site]).toEqual(['', '', '']);
  });

  test('an invalid PHONE, EMAIL or URL answers one 400 type entry per field', async ({ request }) => {
    // R4
    const reply = await postRecord(request, tenantA, name(), { phone: 'call me', mail: 'not-an-email', site: 'example.test' });
    const entries = byPointer(expectErrors(reply, 400, 3));
    expect([...entries.keys()].sort(), JSON.stringify(reply.body)).toEqual([
      '/data/attributes/mail',
      '/data/attributes/phone',
      '/data/attributes/site',
    ]);
    for (const [field, key] of [
      ['phone', 'PHONE'],
      ['mail', 'EMAIL'],
      ['site', 'URL'],
    ] as const) {
      expectEntry(entries.get(`/data/attributes/${field}`), 400, {
        ...VALIDATION,
        code: 'type',
        detail: `Invalid type, expected ${key}`,
        pointer: `/data/attributes/${field}`,
      });
    }
  });

  test('ARRAY keeps any array and refuses an object', async ({ request }) => {
    // R7
    const tags = [1, 'two', null, { three: [3] }, true];
    expect((await roundTrip(request, name(), { tags })).tags).toEqual(tags);
    const reply = await postRecord(request, tenantA, name(), { tags: { one: 1 } });
    expectOneError(reply, 400, {
      ...VALIDATION,
      code: 'type',
      detail: 'Invalid type, expected ARRAY',
      pointer: '/data/attributes/tags',
    });
  });

  test('a string for GEOLOCATION answers 400 type', async ({ request }) => {
    // R8
    const reply = await postRecord(request, tenantA, name(), { geo: '52.09,5.12' });
    expectOneError(reply, 400, {
      ...VALIDATION,
      code: 'type',
      detail: 'Invalid type, expected GEOLOCATION',
      pointer: '/data/attributes/geo',
    });
  });

  test('a duplicate EXTERNAL_ID answers 409 UNIQUE_VIOLATION at the field', async ({ request }) => {
    // R6, R10
    const ext = uniqueName('DUP');
    await create(request, name(), { ext });
    const reply = await postRecord(request, tenantA, name(), { ext });
    const entry = expectOneError(reply, 409, {
      ...CONFLICT,
      code: 'UNIQUE_VIOLATION',
      detail: `Unique constraint violation: field 'ext' in collection '${name()}' already has value '${ext}'`,
      pointer: '/data/attributes/ext',
    });
    expect(entry.meta?.fields, 'a one-field key lists no meta.fields').toBeUndefined();
  });
});

test.describe('P2.05 composite unique key on a record', forSlice('p2/05'), () => {
  let keyed: UserCollection | null = null;

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(240_000);
    const context = await playwright.request.newContext();
    try {
      keyed = await createUserCollection(context, tenantA, [
        { name: 'qty', type: 'INTEGER' },
        { name: 'region', type: 'STRING' },
      ], { name: uniqueName('acc_p205_keys') }, {recordAccess: {canRead: true, canCreate: true, canEdit: true}});
      await setUniqueConstraints(context, tenantA, keyed, [['qty', 'region']]);
    } finally {
      await context.dispose();
    }
  });

  test.afterAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      if (keyed !== null) {
        await deleteCollection(context, tenantA, keyed);
      }
    } finally {
      await context.dispose();
    }
  });

  function name(): string {
    if (keyed === null) {
      throw new Error('fixture not created');
    }
    return keyed.name;
  }

  test('a record repeating a composite unique key answers 409 with one entry per field', async ({ request }) => {
    // R11
    const region = uniqueName('eu');
    await create(request, name(), { qty: 5, region });
    const reply = await postRecord(request, tenantA, name(), { qty: 5, region });
    const entries = expectErrors(reply, 409, 2);
    expect(entries.map((e) => e.source?.pointer), 'one entry per field, in constraint order').toEqual([
      '/data/attributes/qty',
      '/data/attributes/region',
    ]);
    expectEntry(entries[0], 409, {
      ...CONFLICT,
      code: 'UNIQUE_VIOLATION',
      detail: `Unique constraint violation: field 'qty' in collection '${name()}' already has value '5' in combination with 'region'`,
      pointer: '/data/attributes/qty',
      meta: { fields: ['qty', 'region'] },
    });
    expectEntry(entries[1], 409, {
      ...CONFLICT,
      code: 'UNIQUE_VIOLATION',
      detail: `Unique constraint violation: field 'region' in collection '${name()}' already has value '${region}' in combination with 'qty'`,
      pointer: '/data/attributes/region',
      meta: { fields: ['qty', 'region'] },
    });

    // An update into an existing key is refused the same way.
    const other = await create(request, name(), { qty: 6, region });
    const update = await patchRecord(request, tenantA, name(), other, { qty: 5 });
    const updateEntries = expectErrors(update, 409, 2);
    expect(updateEntries.map((e) => [e.code, e.source?.pointer, e.meta?.fields])).toEqual([
      ['UNIQUE_VIOLATION', '/data/attributes/qty', ['qty', 'region']],
      ['UNIQUE_VIOLATION', '/data/attributes/region', ['qty', 'region']],
    ]);
  });

  test('nulls never conflict under a composite unique key', async ({ request }) => {
    // R11
    await create(request, name(), { qty: 7, region: null });
    await create(request, name(), { qty: 7, region: null });
    await create(request, name(), { qty: 7 });
  });
});
