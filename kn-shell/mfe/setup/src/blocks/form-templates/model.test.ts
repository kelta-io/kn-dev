// The form template editor's pure rules (kn-dev spec p6/17 R3, R37, R39).
import { describe, expect, it } from 'vitest';
import type { JsonObject } from '../documents/model.ts';
import { box, INSPECTION, pdfField } from './fixtures.ts';
import {
  addAll,
  boxesOf,
  checkboxGroups,
  choiceOffers,
  copyOf,
  fallbackLabel,
  fieldName,
  fieldOf,
  freePlace,
  type Inspection,
  makeChoice,
  movePlace,
  needsLabel,
  newEdition,
  newForm,
  objectsOf,
  onPage,
  type Place,
  renameField,
  resizePlace,
  unfinishedWrites,
  unmapped,
  withType,
} from './model.ts';

const PAGE = { number: 1, width: 600, height: 800 };
const NONE: ReadonlySet<string> = new Set();
const place = (x: number, y: number, extra: Partial<Place> = {}): Place => ({
  page: 1,
  x,
  y,
  width: 100,
  height: 14,
  ...extra,
});
const names = (item: JsonObject) => objectsOf(item.fields).map((field) => field.name);
const keys = (item: JsonObject) => unmapped(item, INSPECTION).map((entry) => entry.key);
const entry = (name: string) => {
  const found = unmapped({}, INSPECTION).find((candidate) => candidate.pdf.name === name);
  if (found === undefined) throw new Error(`no ${name}`);
  return found;
};

describe('places', () => {
  it('stay on the page when moved or resized', () => {
    expect(movePlace(place(50, 100), 5, -3, PAGE)).toEqual(place(55, 97));
    expect(movePlace(place(50, 100), 999, -999, PAGE)).toEqual(place(500, 0));
    expect(resizePlace(place(550, 100, { width: 20 }), 999, 0, PAGE)).toEqual(place(550, 100, { width: 50 }));
    expect(resizePlace(place(50, 100), -999, -999, PAGE)).toMatchObject({ x: 50, y: 100, width: 2, height: 2 });
  });
  it('never leave it by a rounding error', () => {
    const cut = onPage(place(0, 0, { width: 700 }), { number: 1, width: 595.276, height: 841.89 });
    expect(cut.x + cut.width).toBeLessThanOrEqual(595.276);
  });
});

describe('a box the editor places', () => {
  it('stays when nothing is there, goes to the nearest free spot, and stays on a full page', () => {
    const wanted = place(50, 100);
    expect(freePlace(wanted, [place(50, 100, { page: 2 })], PAGE)).toEqual(wanted);
    const moved = freePlace(wanted, [place(50, 100)], PAGE);
    expect(moved).toMatchObject({ page: 1, width: 100, height: 14 });
    expect(Math.abs(moved.x - 50) + Math.abs(moved.y - 100)).toBeLessThanOrEqual(24);
    expect(moved.y + 14 <= 98 || moved.y >= 116).toBe(true);
    expect(freePlace(wanted, [place(0, 0, { width: 600, height: 800 })], PAGE)).toEqual(wanted);
  });
});

describe('unfinished writes', () => {
  it('say what is still to be chosen, and pass a finished one', () => {
    const writes: JsonObject[] = [
      { collection: '', set: {} },
      { collection: 'choices', set: {} },
      { collection: 'choices', set: { a: { answer: '' }, b: { path: '' }, c: { value: '' }, d: { signedAt: true } } },
      { collection: 'choices', set: { a: { answer: 'x' }, b: { path: 'id' } } },
    ];
    expect(unfinishedWrites({ writes }).map(({ record, field, missing }) => [record, field, missing])).toEqual([
      [1, undefined, 'collection'],
      [2, undefined, 'fields'],
      [3, 'a', 'answer'],
      [3, 'b', 'path'],
    ]);
  });
});

describe('names and labels', () => {
  it('come from the PDF', () => {
    expect(fallbackLabel('form[0].page1[0].f1_01[0]')).toBe('f1 01');
    expect(fieldName('First name and middle initial', NONE)).toBe('firstNameAndMiddle');
    expect(fieldName('1. Résumé', NONE)).toBe('resume');
    expect(fieldName('請求書', NONE)).toBe('field');
    expect(fieldName('Name', new Set(['name', 'name2']))).toBe('name3');
  });
  it('a label that is only the PDF name asks for a better one', () => {
    const [named, unnamed] = ['form[0].page1[0].f1_01[0]', 'form[0].page1[0].f1_02[0]'].map((name) =>
      fieldOf(entry(name), INSPECTION, NONE),
    );
    expect(needsLabel(named as JsonObject)).toBe(false);
    expect(needsLabel(unnamed as JsonObject)).toBe(true);
  });
});

describe('fields of the PDF', () => {
  it('a text field keeps its length, its lines and its border', () => {
    expect(fieldOf(entry('form[0].page1[0].f1_01[0]'), INSPECTION, NONE)).toEqual({
      name: 'fullName',
      label: 'Full name',
      type: 'text',
      pdfField: 'form[0].page1[0].f1_01[0]',
      place: place(50, 100),
      required: true,
      maxLength: 40,
    });
    expect(fieldOf(entry('notes'), INSPECTION, NONE)).toMatchObject({
      lines: 5,
      place: { page: 2, border: 'box' },
    });
  });
  it('radio boxes that share one PDF field become one choice', () => {
    const field = fieldOf(entry('plan'), INSPECTION, NONE);
    expect(field).toMatchObject({ type: 'choice', pdfField: 'plan' });
    expect(field).not.toHaveProperty('place');
    expect(objectsOf(field.options).map((option) => option.value)).toEqual(['basic', 'full']);
  });
  it('push buttons and hidden fields are left out', () => {
    expect(keys({})).not.toContain('print');
    const hidden = { ...INSPECTION, fields: [pdfField('ghost', { boxes: [box(1, 1, null, { width: 0 })] })] };
    expect(unmapped({}, hidden)).toEqual([]);
  });
  it('a PDF field drawn twice needs two form fields', () => {
    const twice: Inspection = { ...INSPECTION, fields: [pdfField('id', { boxes: [box(50, 100), box(50, 300)] })] };
    const second = { fields: [{ name: 'id', label: 'Id', type: 'text', pdfField: 'id', place: place(50, 300) }] };
    expect(unmapped(second, twice).map((left) => left.box.y)).toEqual([100]);
  });
});

describe('the checkbox offer', () => {
  it('needs names that differ in the last index only, and different on values', () => {
    expect(checkboxGroups(INSPECTION).map((group) => group.members.map((pdf) => pdf.label))).toEqual([
      ['Weekly', 'Monthly', 'Yearly'],
    ]);
  });
  it('is confirmed into one choice, also over boxes added before', () => {
    const [group] = checkboxGroups(INSPECTION);
    if (group === undefined) throw new Error('no group');
    const weekly = fieldOf(entry('form[0].page1[0].c1_1[0]'), INSPECTION, NONE);
    const made = makeChoice({ fields: [weekly] }, group, INSPECTION).item;
    expect(objectsOf(made.fields)).toHaveLength(1);
    const [field] = objectsOf(made.fields);
    expect(objectsOf(field?.options).map(({ value, label }) => [value, label])).toEqual([
      ['1', 'Weekly'],
      ['2', 'Monthly'],
      ['3', 'Yearly'],
    ]);
    expect(keys(made).some((key) => key.includes('c1_1'))).toBe(false);
    expect(choiceOffers(made, INSPECTION, NONE)).toEqual([]);
  });
  it('"Add all" leaves the offered boxes for the admin', () => {
    const offers = choiceOffers({}, INSPECTION, NONE);
    const all = addAll({}, INSPECTION, unmapped({}, INSPECTION), offers);
    expect(names(all)).toEqual(['fullName', 'f102', 'plan', 'extra1', 'extra2', 'notes']);
    expect(keys(all).filter((key) => key.includes('c1_1'))).toHaveLength(3);
  });
});

describe('editing', () => {
  it('a type keeps only the members it may have', () => {
    const text = {
      name: 'a',
      label: 'A',
      type: 'text',
      place: place(1, 1),
      maxLength: 5,
      pattern: 'x',
      required: true,
    };
    expect(withType(text, 'money', PAGE)).toEqual({
      name: 'a',
      label: 'A',
      type: 'money',
      place: place(1, 1),
      required: true,
      format: { kind: 'number', digits: 6, minDigits: 2 },
      align: 'end',
    });
    const choice = withType(text, 'choice', PAGE);
    expect(choice).not.toHaveProperty('place');
    expect(objectsOf(choice.options)).toHaveLength(2);
    expect(withType(choice, 'checkbox', PAGE)).toEqual({
      name: 'a',
      label: 'A',
      type: 'checkbox',
      place: place(1, 1),
      required: true,
    });
  });
  it('money starts with two decimals at the end of its box, and keeps what the admin chose', () => {
    const field: JsonObject = { name: 'a', label: 'A', type: 'text', place: place(1, 1) };
    expect(withType({ ...field, align: 'center' }, 'money', PAGE)).toMatchObject({ align: 'center' });
    // A stored money field is left as it is.
    const stored: JsonObject = { ...field, type: 'money' };
    expect(withType(stored, 'money', PAGE)).toBe(stored);
    const money = withType(field, 'money', PAGE);
    expect(withType(money, 'text', PAGE)).toEqual(field);
    expect(withType(money, 'number', PAGE)).toEqual({ ...field, type: 'number', align: 'end' });
  });
  it('a rename follows into the rules and the writes', () => {
    const item: JsonObject = {
      fields: [{ name: 'exempt' }, { name: 'extra' }],
      rules: [
        {
          name: 'alone',
          field: 'exempt',
          message: 'No',
          when: { all: [{ path: 'exempt', op: 'eq', value: 'exempt' }, { not: { path: 'extra', op: 'isNull' } }] },
        },
      ],
      writes: [{ collection: 'choices', set: { flag: { answer: 'exempt' }, fixed: { value: 'exempt' } } }],
    };
    expect(renameField(item, 0, 'free')).toEqual({
      fields: [{ name: 'free' }, { name: 'extra' }],
      rules: [
        {
          name: 'alone',
          field: 'free',
          message: 'No',
          when: { all: [{ path: 'free', op: 'eq', value: 'exempt' }, { not: { path: 'extra', op: 'isNull' } }] },
        },
      ],
      writes: [{ collection: 'choices', set: { flag: { answer: 'free' }, fixed: { value: 'exempt' } } }],
    });
  });
});

describe('a new edition', () => {
  const [group] = checkboxGroups(INSPECTION);
  if (group === undefined) throw new Error('no group');
  const mapped = addAll({}, INSPECTION, unmapped({}, INSPECTION), [group]);
  const renamed = makeChoice(mapped, group, INSPECTION).item;
  // The admin gave the options values of their own.
  const item: JsonObject = {
    ...renamed,
    source: 'b2xk',
    fields: objectsOf(renamed.fields).map((field) =>
      field.name === 'c11'
        ? {
            ...field,
            options: objectsOf(field.options).map((option, at) => ({
              ...option,
              value: ['week', 'month', 'year'][at] ?? '',
            })),
          }
        : field,
    ),
    signature: { statement: 'I agree.', place: place(50, 700) },
  };
  const next: Inspection = {
    ...INSPECTION,
    fields: [
      ...INSPECTION.fields
        .filter((pdf) => pdf.name !== 'extra2')
        .map((pdf) =>
          pdf.name.includes('c1_1') || pdf.name.includes('f1_02')
            ? { ...pdf, boxes: pdf.boxes.map((old) => ({ ...old, y: old.y + 30 })) }
            : pdf,
        ),
      pdfField('added', { boxes: [box(300, 300)] }),
    ],
  };
  const edition = newEdition(item, INSPECTION, next, 'bmV3');
  const marked = boxesOf(edition.item).filter((entry) => edition.check.has(entry.place));

  it('moves each field to its new box and marks it', () => {
    expect(edition.item.source).toBe('bmV3');
    expect(marked.map((entry) => [entry.kind, entry.place.x, entry.place.y])).toEqual([
      ['field', 50, 160],
      ['option', 50, 230],
      ['option', 120, 230],
      ['option', 190, 230],
      // It has no PDF field to follow.
      ['signature', 50, 700],
    ]);
  });
  it('keeps what the admin wrote', () => {
    const choice = objectsOf(edition.item.fields).find((field) => field.name === 'c11');
    expect(objectsOf(choice?.options).map((option) => option.value)).toEqual(['week', 'month', 'year']);
  });
  it('takes out and lists a field whose PDF field is gone, and offers the added one', () => {
    expect(edition.gone.map((field) => field.name)).toEqual(['extra2']);
    expect(names(edition.item)).not.toContain('extra2');
    expect(unmapped(edition.item, next).map((left) => left.key)).toEqual(['added']);
  });
  it('leaves a box the admin adjusted when the PDF did not move it', () => {
    const own = place(55, 102);
    const moved = {
      ...item,
      fields: objectsOf(item.fields).map((f) => (f.name === 'fullName' ? { ...f, place: own } : f)),
    };
    const again = newEdition(moved, INSPECTION, next, 'bmV3');
    expect(objectsOf(again.item.fields)[0]?.place).toBe(own);
    expect(again.check.has(own)).toBe(false);
  });
});

describe('a copy and a new form', () => {
  it('a copy is inactive, under its own key and window', () => {
    const copy = copyOf(
      {
        key: 'a',
        label: 'A',
        active: true,
        availableUntil: '2026-12-31',
        source: 'eA==',
        permission: null,
        createdAt: 'x',
      },
      { key: 'b', label: 'B', from: '2027-01-01', until: '' },
    );
    expect(copy).toEqual({ key: 'b', label: 'B', active: false, source: 'eA==', availableFrom: '2027-01-01' });
  });
  it('a new form starts with one field and the signature', () => {
    const form = { key: 'k', label: 'K', collection: 'orders', signer: 'owner', source: 'eA==' };
    const texts = { statement: 'I agree.', fieldLabel: 'New field' };
    const made = newForm({ ...form, ...texts }, INSPECTION);
    expect(made).toMatchObject({ ...form, active: false });
    expect(names(made)).toEqual(['fullName']);
    expect(made.signature).toEqual({ statement: 'I agree.', place: place(50, 700) });
    const bare = newForm({ ...form, ...texts }, { ...INSPECTION, fields: [] });
    expect(names(bare)).toEqual(['newField']);
    expect(bare.signature).toMatchObject({ place: { page: 1, x: 40, y: 740 } });
  });
  it('puts the signature of a PDF without a signature field on none of its boxes', () => {
    const boxes = [box(30, 730, null, { width: 300, height: 40 }), box(30, 690, null, { width: 300, height: 30 })];
    const form = { key: 'k', label: 'K', collection: 'orders', signer: 'owner', source: 'eA==' };
    const texts = { statement: 'I agree.', fieldLabel: 'New field' };
    const made = newForm({ ...form, ...texts }, { ...INSPECTION, fields: [pdfField('a', { boxes })] });
    const at = (made.signature as { place: Place }).place;
    expect(at).toMatchObject({ page: 1, width: 200, height: 24 });
    for (const other of boxes) {
      expect(
        at.x >= other.x + other.width ||
          at.x + at.width <= other.x ||
          at.y >= other.y + other.height ||
          at.y + at.height <= other.y,
      ).toBe(true);
    }
  });
});
