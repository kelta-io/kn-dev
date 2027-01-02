// The pure rules of a form designed as a layout (kn-dev spec p6/18 R14, R15, R22, R24).
import { describe, expect, it } from 'vitest';
import type { Json, JsonObject } from '../documents/model.ts';
import { layoutBoxes, missingBoxes, newDesign, removeField, withField } from './layout.ts';
import { renameField, withType } from './model.ts';

const text = (value: string): JsonObject => ({ type: 'text', text: value });
const mark = (field: string, option?: string): JsonObject => ({
  type: 'answerMark',
  field,
  ...(option === undefined ? {} : { option }),
});
const choice = (...values: string[]): JsonObject => ({
  name: 'colour',
  label: 'Colour',
  type: 'choice',
  options: values.map((value) => ({ value, label: value.toUpperCase() })),
});
const form = (fields: Json[], body: Json[]): JsonObject => ({ fields, layout: { body } });

const GRID: JsonObject = {
  type: 'grid',
  columns: [{ width: { fr: 1 } }],
  rows: [{ cells: [{ blocks: [{ type: 'paragraph', content: [mark('colour', 'a'), text(' A')] }] }] }],
};

describe('layoutBoxes', () => {
  it('finds every box and the innermost block that holds it', () => {
    const item = form([], [{ type: 'answer', field: 'name', height: 7 }, GRID, { type: 'signature', height: 15 }]);
    expect(layoutBoxes(item)).toEqual([
      { type: 'answer', field: 'name', option: undefined, block: ['layout', 'body', 0] },
      {
        type: 'answerMark',
        field: 'colour',
        option: 'a',
        block: ['layout', 'body', 1, 'rows', 0, 'cells', 0, 'blocks', 0],
      },
      { type: 'signature', field: '', option: undefined, block: ['layout', 'body', 2] },
    ]);
  });
});

describe('missingBoxes', () => {
  it('places a text field in a box as high as its lines', () => {
    const field = { name: 'name', label: 'Name', type: 'text' };
    expect(missingBoxes(field, [])).toEqual([{ type: 'answer', field: 'name', height: 7, border: 'box' }]);
    expect(missingBoxes({ ...field, lines: 3 }, [])).toEqual([
      { type: 'answer', field: 'name', height: 17, border: 'box' },
    ]);
  });

  it('places only the options a choice still lacks', () => {
    const item = form([choice('a', 'b')], [GRID]);
    const [block] = missingBoxes(choice('a', 'b'), layoutBoxes(item));
    expect(block).toEqual({ type: 'paragraph', content: [mark('colour', 'b'), text(' B')] });
    expect(missingBoxes(choice('a'), layoutBoxes(item))).toEqual([]);
  });

  it('places a checkbox with its label', () => {
    expect(missingBoxes({ name: 'yes', label: 'I agree', type: 'checkbox' }, [])).toEqual([
      { type: 'paragraph', content: [mark('yes'), text(' I agree')] },
    ]);
  });
});

describe('a field and its boxes change together', () => {
  const line = { type: 'paragraph', content: [mark('colour', 'a'), text(' A  '), mark('colour', 'b'), text(' B')] };
  const item = form([choice('a', 'b')], [line]);

  it('renames the field in its boxes', () => {
    expect(layoutBoxes(renameField(item, 0, 'paint')).map((box) => box.field)).toEqual(['paint', 'paint']);
  });

  it('a mark follows its option’s new value', () => {
    expect(layoutBoxes(withField(item, 0, choice('a', 'c'))).map((box) => box.option)).toEqual(['a', 'c']);
  });

  it('a removed option takes its mark', () => {
    expect(layoutBoxes(withField(item, 0, choice('b'))).map((box) => box.option)).toEqual(['b']);
  });

  it('a type that takes another kind of box leaves the field unplaced', () => {
    const next = withType(choice('a', 'b'), 'text', undefined, false);
    expect(next).toEqual({ name: 'colour', label: 'Colour', type: 'text' });
    expect(layoutBoxes(withField(item, 0, next))).toEqual([]);
  });

  it('a type that takes the same box keeps it', () => {
    const name = { name: 'n', label: 'N', type: 'text' };
    const placed = form([name], [{ type: 'answer', field: 'n', height: 7 }]);
    expect(layoutBoxes(withField(placed, 0, { ...name, type: 'date' }))).toHaveLength(1);
  });

  it('removing a field removes its boxes, a paragraph of nothing else, and no other block', () => {
    const only = { type: 'paragraph', content: [mark('colour', 'a'), text(' ')] };
    const empty = { type: 'paragraph', content: [] };
    const next = removeField(form([choice('a', 'b')], [only, empty, GRID]), 0);
    expect(next.fields).toEqual([]);
    expect(layoutBoxes(next)).toEqual([]);
    expect((next.layout as JsonObject).body).toHaveLength(2);
  });
});

describe('newDesign', () => {
  it('is an inactive form with every box a form needs, and no PDF', () => {
    const item = newDesign({
      key: 'visit',
      label: 'Visit',
      collection: 'visits',
      signer: 'user',
      statement: 'True.',
      fieldLabel: 'New field',
      signatureLabel: 'Signature',
      dateLabel: 'Date',
    });
    expect(item).toMatchObject({ key: 'visit', active: false, signer: 'user', signature: { statement: 'True.' } });
    expect(item).not.toHaveProperty('source');
    expect(item).not.toHaveProperty('statement');
    expect(item.fields).toEqual([{ name: 'newField', label: 'New field', type: 'text' }]);
    expect(layoutBoxes(item).map((box) => box.type)).toEqual(['answer', 'statement', 'signature', 'signedOn']);
  });
});
