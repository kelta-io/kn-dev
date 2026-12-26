/**
 * P1.03 / P1.08 — the record validator on a user collection: the field-constraint codes, their
 * pointers and details, several problems in one write, coercion and defaults (kn-dev spec
 * specs/p1/03-kernel-metadata.md R8–R10, R12–R16; the error envelope of spec p1/08 R31).
 *
 * Kelta Next suite. The former `@contract` cases of kn-acceptance's api/tests/errors/validation.spec.ts,
 * ported with Kelta Next's shape only (kn-dev spec ops/acceptance-in-kn-dev.md §4). Four were not
 * ported: `pattern` and `unique` on create (record-crud.spec.ts › a validation error points at the
 * field, › a duplicate unique value is refused check both), "a PATCH checks only the attributes in
 * its body" and "an attribute the collection does not define is ignored".
 *
 * Every case waits for 07 / 08 (gateOnRecordSlices). Two user collections `acc_p103v…` are made
 * once for the file and deleted after it; every refused write leaves nothing behind. Environment:
 * see ../support/records.ts.
 */
import { expect, test } from '@playwright/test';
import {
  byPointer,
  call,
  createNamedCollection,
  createRecord,
  deleteCollection,
  expectEntry,
  expectError,
  expectErrors,
  expectOneError,
  gateOnRecordSlices,
  patchRecord,
  postRecord,
  resourceOf,
  show,
  targetOf,
  tenantA,
  uniqueName,
  type UserCollection,
} from '../support/records';
import { wire } from '../../support/wire';

const ZERO_UUID = '00000000-0000-0000-0000-000000000000'; // internal

const VALIDATION = { title: 'Validation Error' } as const;

test.describe('P1.03 record validation', () => {
  gateOnRecordSlices();

  let target: UserCollection | null = null;
  let subject: UserCollection | null = null;

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(180_000);
    const context = await playwright.request.newContext();
    try {
      const prefix = uniqueName('acc_p103v');
      target = await createNamedCollection(context, tenantA, `${prefix}_tgt`, [{ name: 'label', type: 'STRING' }], true, {canRead: true});
      subject = await createNamedCollection(context, tenantA, `${prefix}_sub`, [
        { name: 'req', type: 'STRING', required: true },
        { name: 'num', type: 'INTEGER', constraints: { minValue: 1, maxValue: 10 } },
        { name: 'code', type: 'STRING', constraints: { pattern: '^[A-Z]{3}$' } },
        { name: 'txt', type: 'STRING', constraints: { minLength: 2, maxLength: 5 } },
        { name: 'uniq', type: 'STRING', uniqueConstraint: true },
        { name: 'ref', type: 'LOOKUP', relationshipName: 'ref', relationships: targetOf(target.id) },
        { name: 'flag', type: 'BOOLEAN' },
        { name: 'amount', type: 'DOUBLE' },
        { name: 'day', type: 'DATE' },
        { name: 'status', type: 'STRING', constraints: { enumValues: ['draft', 'done'] }, defaultValue: 'draft' },
      ], true, {canRead: true, canCreate: true, canEdit: true});
      await createRecord(context, tenantA, subject.name, { req: 'seed', uniq: 'taken' });
    } finally {
      await context.dispose();
    }
  });

  test.afterAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      for (const collection of [subject, target]) {
        if (collection !== null) {
          await deleteCollection(context, tenantA, collection);
        }
      }
    } finally {
      await context.dispose();
    }
  });

  function names(): { subject: string; target: string } {
    if (subject === null || target === null) {
      throw new Error('fixture not created');
    }
    return { subject: subject.name, target: target.name };
  }

  test.describe('field constraints: the code is the constraint name, source.pointer names the field', () => {
    test('nullable: a create without a required field answers 400 nullable', async ({ request }) => {
      // R8
      expectOneError(await postRecord(request, tenantA, names().subject, {}), 400, {
        ...VALIDATION,
        code: 'nullable',
        detail: 'Field is required',
        pointer: '/data/attributes/req',
      });
    });

    test('type: a string for a BOOLEAN field answers 400 type', async ({ request }) => {
      // R12
      expectOneError(await postRecord(request, tenantA, names().subject, { req: 'x', flag: 'notbool' }), 400, {
        ...VALIDATION,
        code: 'type',
        detail: 'Invalid type, expected BOOLEAN',
        pointer: '/data/attributes/flag',
      });
    });

    test('type: a wrong value for INTEGER, DOUBLE and DATE fields answers one 400 type entry per field', async ({ request }) => {
      // R12: the accepted values per basic type (BOOLEAN is the case above).
      const reply = await postRecord(request, tenantA, names().subject, { req: 'x', num: 'abc', amount: 'x', day: 'not-a-date' });
      const entries = byPointer(expectErrors(reply, 400, 3));
      expect([...entries.keys()].sort(), show(reply)).toEqual([
        '/data/attributes/amount',
        '/data/attributes/day',
        '/data/attributes/num',
      ]);
      for (const [field, key] of [
        ['num', 'INTEGER'],
        ['amount', 'DOUBLE'],
        ['day', 'DATE'],
      ] as const) {
        expectEntry(entries.get(`/data/attributes/${field}`), 400, {
          ...VALIDATION,
          code: 'type',
          detail: `Invalid type, expected ${key}`,
          pointer: `/data/attributes/${field}`,
        });
      }
    });

    test('minValue: a number below the field minimum answers 400 minValue', async ({ request }) => {
      // R9
      expectOneError(await postRecord(request, tenantA, names().subject, { req: 'x', num: 0 }), 400, {
        ...VALIDATION,
        code: 'minValue',
        detail: 'Value must be >= 1.0',
        pointer: '/data/attributes/num',
      });
    });

    test('maxValue: a number above the field maximum answers 400 maxValue', async ({ request }) => {
      // R9
      expectOneError(await postRecord(request, tenantA, names().subject, { req: 'x', num: 11 }), 400, {
        ...VALIDATION,
        code: 'maxValue',
        detail: 'Value must be <= 10.0',
        pointer: '/data/attributes/num',
      });
    });

    test('maxLength: a string longer than the field maximum answers 400 maxLength', async ({ request }) => {
      // R9
      expectOneError(await postRecord(request, tenantA, names().subject, { req: 'x', txt: 'abcdefg' }), 400, {
        ...VALIDATION,
        code: 'maxLength',
        detail: 'Length must be <= 5',
        pointer: '/data/attributes/txt',
      });
    });

    test('enum: a STRING value outside the field enumValues answers 400 enum', async ({ request }) => {
      // R9: an enum on a basic STRING field (Phase 1 has no PICKLIST).
      expectOneError(await postRecord(request, tenantA, names().subject, { req: 'x', status: 'nope' }), 400, {
        ...VALIDATION,
        code: 'enum',
        detail: 'Value must be one of: draft, done',
        pointer: '/data/attributes/status',
      });
    });
  });

  test('reference: a LOOKUP to a record that does not exist answers 400 reference with its meta', async ({ request }) => {
    // R10: meta.field, meta.targetCollection and meta.value
    const { subject: name, target: targetName } = names();
    if (target === null) throw new Error('target fixture not created');
    const targetRow = await call(request, tenantA, 'GET', `/api/collections/${target.id}`);
    expect(targetRow.status, show(targetRow)).toBe(200);
    const prefix = String(resourceOf(targetRow).attributes.idPrefix);
    const missing = wire(prefix, ZERO_UUID);
    const reference = (id: string) => ({ ref: { data: { type: targetName, id } } });
    // P2/40 D6 and P10/09 R22: a well-formed missing target reaches reference validation.
    expectOneError(await postRecord(request, tenantA, name, { req: 'x' }, reference(missing)), 400, {
      ...VALIDATION,
      code: 'reference',
      detail: `Referenced record '${missing}' does not exist in collection '${targetName}' (field ref)`,
      pointer: '/data/relationships/ref',
      meta: { field: 'ref', targetCollection: targetName, value: missing },
    });
    const invalid = expectError(await postRecord(request, tenantA, name, { req: 'x' }, reference(wire('usr', ZERO_UUID))), 400, 'INVALID_ID');
    expect(invalid.source?.pointer).toBe('/data/relationships/ref/data/id');
    expect(invalid.meta).toMatchObject({ reason: 'wrongIdPrefix', expectedPrefix: prefix });
  });

  test('several problems in one create produce one entry per field, sharing one requestId', async ({ request }) => {
    // R8, spec p1/08 R31
    const reply = await postRecord(request, tenantA, names().subject, { num: 0, txt: 'a' });
    const errors = expectErrors(reply, 400, 3);
    const entries = byPointer(errors);
    expect([...entries.keys()].sort(), show(reply)).toEqual([
      '/data/attributes/num',
      '/data/attributes/req',
      '/data/attributes/txt',
    ]);
    expectEntry(entries.get('/data/attributes/req'), 400, { ...VALIDATION, code: 'nullable', pointer: '/data/attributes/req' });
    expectEntry(entries.get('/data/attributes/num'), 400, { ...VALIDATION, code: 'minValue', pointer: '/data/attributes/num' });
    expectEntry(entries.get('/data/attributes/txt'), 400, { ...VALIDATION, code: 'minLength', pointer: '/data/attributes/txt' });
    expect(new Set(errors.map((e) => e.meta?.requestId)).size, show(reply)).toBe(1);
  });

  test.describe('record writes: what the validator checks, coerces and fills', () => {
    test('a null value stops at nullable and a wrong type stops at type: no rule entry follows either', async ({ request }) => {
      // R8: `code: null` skips its pattern; `txt: 123456` (6 characters, maxLength 5) and `num: "x"`
      // (minValue 1) answer `type` only.
      const reply = await postRecord(request, tenantA, names().subject, { req: null, code: null, num: 'x', txt: 123456 });
      const entries = byPointer(expectErrors(reply, 400, 3));
      expect([...entries.keys()].sort(), show(reply)).toEqual([
        '/data/attributes/num',
        '/data/attributes/req',
        '/data/attributes/txt',
      ]);
      expectEntry(entries.get('/data/attributes/req'), 400, {
        ...VALIDATION,
        code: 'nullable',
        detail: 'Field is required',
        pointer: '/data/attributes/req',
      });
      expectEntry(entries.get('/data/attributes/num'), 400, {
        ...VALIDATION,
        code: 'type',
        detail: 'Invalid type, expected INTEGER',
        pointer: '/data/attributes/num',
      });
      expectEntry(entries.get('/data/attributes/txt'), 400, {
        ...VALIDATION,
        code: 'type',
        detail: 'Invalid type, expected STRING',
        pointer: '/data/attributes/txt',
      });
    });

    test('numeric and boolean strings are coerced before validation and stored as numbers and booleans', async ({ request }) => {
      // R13
      const name = names().subject;
      const reply = await postRecord(request, tenantA, name, { req: 'x', num: '7', amount: '1.5', flag: ' TRUE ' });
      expect(reply.status, show(reply)).toBe(201);
      expect(resourceOf(reply).attributes, show(reply)).toMatchObject({ num: 7, amount: 1.5, flag: true });

      const integral = await postRecord(request, tenantA, name, { req: 'x', num: '10.0', flag: 'false' });
      expect(integral.status, show(integral)).toBe(201);
      expect(resourceOf(integral).attributes, show(integral)).toMatchObject({ num: 10, flag: false });
    });

    test("a create fills a field it leaves out with the field's defaultValue", async ({ request }) => {
      // R14
      const reply = await postRecord(request, tenantA, names().subject, { req: 'x' });
      expect(reply.status, show(reply)).toBe(201);
      expect(resourceOf(reply).attributes.status, show(reply)).toBe('draft');
    });

    test("unique: an update that sends the record's own unique value back answers 200", async ({ request }) => {
      // R15: on update the record itself does not count.
      const name = names().subject;
      const value = uniqueName('own');
      const created = await createRecord(request, tenantA, name, { req: 'x', uniq: value });
      const reply = await patchRecord(request, tenantA, name, created.id, { uniq: value });
      expect(reply.status, show(reply)).toBe(200);
      expect(resourceOf(reply).attributes.uniq, show(reply)).toBe(value);
    });
  });
});
