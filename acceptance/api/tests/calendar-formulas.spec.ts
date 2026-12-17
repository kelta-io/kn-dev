/** P10.20 R25–R27: the validation and seal hosts read tenant calendars. */
import { expect, test } from '@playwright/test';
import {
  call,
  createUserCollection,
  deleteCollection,
  errorsOf,
  patch,
  postField,
  postRecord,
  relationTo,
  resourceOf,
  show,
  tenantA,
  uniqueName,
  type UserCollection,
} from '../support/collections';
import { forSlice } from '../support/slices';

test.describe('calendar formulas', forSlice('p10/20'), () => {
  let collection: UserCollection | undefined;
  let calendar: string;
  let name: string;
  const rows: Array<{ type: string; id: string }> = [];

  test.beforeEach(async ({ request }) => {
    name = uniqueName('acc-cal').replaceAll('_', '-');
    const created = await postRecord(request, tenantA, 'calendars', { key: name, displayName: name, timeZone: 'UTC' });
    expect(created.status, show(created)).toBe(201);
    calendar = resourceOf(created).id;
    rows.push({ type: 'calendars', id: calendar });
    const workDays = await postRecord(request, tenantA, 'calendar-rules', {
      effectiveFrom: '2000-01-01', workDays: [1, 2, 3, 4, 5],
    }, { calendar: relationTo('calendars', calendar) });
    expect(workDays.status, show(workDays)).toBe(201);
    rows.push({ type: 'calendar-rules', id: resourceOf(workDays).id });
    collection = await createUserCollection(request, tenantA, [
      { name: 'title', type: 'STRING' }, { name: 'due', type: 'DATE', required: true },
    ], {}, { recordAccess: { canCreate: true, canEdit: true, canRead: true } });
  });

  test.afterEach(async ({ request }) => {
    for (const { type, id } of rows.splice(0).reverse()) {
      await call(request, tenantA, 'DELETE', `/api/${type}/${id}`);
    }
    if (collection) await deleteCollection(request, tenantA, collection);
    collection = undefined;
  });

  test('a validation rule uses the tenant calendar to admit working days', async ({ request }) => {
    const owner = collection!;
    const relationships = { collectionId: relationTo('collections', owner.id) };
    const expression = `NOT(ISWORKINGDAY(due, '${name}'))`;
    const addRule = (formula: string) => postRecord(request, tenantA, 'validation-rules', {
      name: 'working-days', errorConditionFormula: formula, errorMessage: 'Choose a working day',
    }, relationships);
    const unknown = await addRule(`NOT(ISWORKINGDAY(due, '${name}-absent'))`);
    expect(unknown.status, show(unknown)).toBe(400);
    const checked = await addRule(expression);
    expect(checked.status, show(checked)).toBe(201);
    rows.push({ type: 'validation-rules', id: resourceOf(checked).id });

    const monday = await postRecord(request, tenantA, owner.name, { title: 'Monday', due: '2026-01-05' });
    expect(monday.status, show(monday)).toBe(201);
    const weekend = await postRecord(request, tenantA, owner.name, { title: 'Weekend', due: '2026-01-03' });
    expect(weekend.status, show(weekend)).toBe(422);
    expect(errorsOf(weekend)[0]).toMatchObject({ code: 'VALIDATION_RULE_FAILED', detail: 'Choose a working day' });
  });

  test('calendar calls are refused in formula checks and derived fields', async ({ request }) => {
    const owner = collection!;
    const relationships = { collectionId: relationTo('collections', owner.id) };
    const expression = `NOT(ISWORKINGDAY(due, '${name}'))`;
    const check = await postRecord(request, tenantA, 'formula-checks', { expression, returnType: 'BOOLEAN' }, relationships);
    expect(check.status, show(check)).toBe(201);
    expect(resourceOf(check).attributes).toMatchObject({
      valid: false,
      diagnostics: expect.arrayContaining([expect.objectContaining({ code: 'CALENDAR_UNAVAILABLE' })]),
    });
    const derived = await postField(request, tenantA, owner.id, {
      name: 'isWeekend', type: 'FORMULA', formula: { expression, returnType: 'BOOLEAN' },
    });
    expect(derived.status, show(derived)).toBe(400);
    expect(errorsOf(derived)[0]?.code).toBe('FORMULA_INVALID');
    expect(JSON.stringify(errorsOf(derived)[0]?.meta)).toContain('CALENDAR_UNAVAILABLE');
  });

  test('a cutoff seals a past record and an undefined date fails closed', async ({ request }) => {
    const owner = collection!;
    const cutoff = await postRecord(request, tenantA, 'cutoff-rules', {
      key: 'entry', effectiveFrom: '2000-01-01', anchor: 'reference-date', localTime: '12:00',
    }, { calendar: relationTo('calendars', calendar) });
    expect(cutoff.status, show(cutoff)).toBe(201);
    rows.push({ type: 'cutoff-rules', id: resourceOf(cutoff).id });

    const seal = await postRecord(request, tenantA, 'seal-rules', {
      name: 'entry-cutoff', errorMessage: 'The cutoff has passed', condition: `CUTOFFREACHED('entry', due, '${name}')`, operations: ['update'], allowedFields: [],
    }, { collectionId: relationTo('collections', owner.id) });
    expect(seal.status, show(seal)).toBe(201);
    rows.push({ type: 'seal-rules', id: resourceOf(seal).id });

    for (const [due, status, code] of [
      ['2001-01-01', 409, 'RECORD_SEALED'],
      ['1999-01-01', 409, 'SEAL_RULE_ERROR'],
      ['2099-01-01', 200, undefined],
    ] as const) {
      const created = await postRecord(request, tenantA, owner.name, { title: 'Before', due });
      expect(created.status, show(created)).toBe(201);
      const id = resourceOf(created).id;
      const updated = await patch(request, tenantA, owner.name, id, { title: 'After' });
      expect(updated.status, show(updated)).toBe(status);
      if (code) expect(errorsOf(updated)[0]?.code).toBe(code);
      const stored = await call(request, tenantA, 'GET', `/api/${owner.name}/${id}`);
      expect(stored.status, show(stored)).toBe(200);
      expect(resourceOf(stored).attributes.title).toBe(code ? 'Before' : 'After');
    }
  });
});
