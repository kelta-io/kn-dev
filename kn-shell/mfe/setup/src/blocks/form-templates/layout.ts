// The pure rules of a form designed as a layout (kn-dev spec p6/18 R14, R15, R22, R24): which answer
// boxes stand in its blocks, which are missing, and the boxes of a field. The server judges a
// layout; nothing here refuses one.
import { blockPaths, isObject, type Json, type JsonObject, type Path, pointerOf, within } from '../documents/model.ts';
import { fieldName, listOf, objectsOf, textOf } from './model.ts';

export const isDesigned = (item: JsonObject): boolean => isObject(item.layout);

const BOXES = ['answer', 'answerMark', 'signature', 'signedOn', 'statement'] as const;

/** An answer box in the layout: a block, or an inline of the block at `block`. */
export interface LayoutBox {
  readonly type: (typeof BOXES)[number];
  readonly field: string;
  readonly option: string | undefined;
  /** The block it is, or is in. */
  readonly block: Path;
}

/** Every answer box of the layout's body, in its order. */
export function layoutBoxes(item: JsonObject): readonly LayoutBox[] {
  const found: LayoutBox[] = [];
  const blocks = blockPaths(item, [['layout', 'body']]);
  // The paths are in the document's order, so the last one that holds a box is the innermost.
  const blockAt = (path: Path) => blocks.findLast((block) => within(pointerOf(path), block)) ?? [];
  const walk = (value: Json | undefined, path: Path) => {
    if (Array.isArray(value)) {
      (value as readonly Json[]).forEach((child, index) => {
        walk(child, [...path, index]);
      });
    } else if (isObject(value)) {
      const type = BOXES.find((name) => name === value.type);
      if (type !== undefined) {
        const option = typeof value.option === 'string' ? value.option : undefined;
        found.push({ type, field: textOf(value.field), option, block: blockAt(path) });
      }
      for (const [key, child] of Object.entries(value)) walk(child, [...path, key]);
    }
  };
  const layout = isObject(item.layout) ? item.layout : {};
  walk(layout.body, ['layout', 'body']);
  return found;
}

const words = (text: string): JsonObject => ({ type: 'text', text });

/** The space between an option's label and the next square: no-break ones, so it is not trimmed. */
const APART = '\u00a0\u00a0\u00a0';

/** The boxes `field` still lacks, as the blocks that place them; none when it has them all. */
export function missingBoxes(field: JsonObject, boxes: readonly LayoutBox[]): readonly JsonObject[] {
  const name = textOf(field.name);
  const own = boxes.filter((box) => box.field === name);
  if (field.type === 'checkbox') {
    if (own.some((box) => box.type === 'answerMark')) return [];
    return [{ type: 'paragraph', content: [{ type: 'answerMark', field: name }, words(` ${textOf(field.label)}`)] }];
  }
  if (field.type === 'choice') {
    const left = objectsOf(field.options).filter((option) => !own.some((box) => box.option === option.value));
    if (left.length === 0) return [];
    const content = left.flatMap((option, index) => [
      { type: 'answerMark', field: name, option: textOf(option.value) },
      words(` ${textOf(option.label)}${index === left.length - 1 ? '' : APART}`),
    ]);
    return [{ type: 'paragraph', content }];
  }
  if (own.some((box) => box.type === 'answer')) return [];
  const lines = typeof field.lines === 'number' ? field.lines : 1;
  return [{ type: 'answer', field: name, height: lines > 1 ? Math.min(lines * 5 + 2, 200) : 7, border: 'box' }];
}

const isBoxOf = (value: Json, name: string): value is JsonObject =>
  isObject(value) && (value.type === 'answer' || value.type === 'answerMark') && value.field === name;

/** `value` with each of `field`'s boxes changed; null takes the box out, and a paragraph left empty. */
function mapBoxes(value: Json, field: string, to: (box: JsonObject) => JsonObject | null): Json {
  if (Array.isArray(value)) {
    return (value as readonly Json[]).flatMap((child): Json[] => {
      if (isBoxOf(child, field)) {
        const next = to(child);
        return next === null ? [] : [next];
      }
      const next = mapBoxes(child, field, to);
      const emptied =
        next !== child && isObject(next) && next.type === 'paragraph' && listOf(next.content).every(isBlankText);
      return emptied ? [] : [next];
    });
  }
  if (!isObject(value)) return value;
  let changed = false;
  const entries = Object.entries(value).map(([key, child]): [string, Json] => {
    const next = mapBoxes(child, field, to);
    changed ||= !same(next, child);
    return [key, next];
  });
  return changed ? Object.fromEntries(entries) : value;
}

const same = (a: Json, b: Json): boolean =>
  a === b ||
  (Array.isArray(a) && Array.isArray(b) && a.length === b.length && a.every((entry, index) => entry === b[index]));
const isBlankText = (value: Json): boolean =>
  isObject(value) && value.type === 'text' && textOf(value.text).trim() === '';

function inLayout(item: JsonObject, field: string, to: (box: JsonObject) => JsonObject | null): JsonObject {
  return isObject(item.layout) ? { ...item, layout: mapBoxes(item.layout, field, to) } : item;
}

/** The boxes of a field renamed from `from` to `to` follow it. */
export const renameBoxes = (item: JsonObject, from: string, to: string): JsonObject =>
  inLayout(item, from, (box) => ({ ...box, field: to }));

/** `item` without field `index` and its boxes. */
export function removeField(item: JsonObject, index: number): JsonObject {
  const fields = listOf(item.fields);
  const field = fields[index];
  const without = { ...item, fields: fields.filter((_, at) => at !== index) };
  return isObject(field) ? inLayout(without, textOf(field.name), () => null) : without;
}

const kindOf = (field: JsonObject): string =>
  field.type === 'checkbox' || field.type === 'choice' ? String(field.type) : 'answer';

/**
 * `item` with `next` in place of field `index`, and the field's boxes still its own: a mark follows
 * the option it stands for, and a box the new type cannot have goes, so the field is unplaced.
 */
export function withField(item: JsonObject, index: number, next: JsonObject): JsonObject {
  const fields = listOf(item.fields);
  const was = fields[index];
  const now = { ...item, fields: fields.map((field, at) => (at === index ? next : field)) };
  if (!isObject(was)) return now;
  const name = textOf(next.name);
  if (kindOf(was) !== kindOf(next)) return inLayout(now, name, () => null);
  if (next.type !== 'choice') return now;
  const before = objectsOf(was.options).map((option) => textOf(option.value));
  const after = objectsOf(next.options).map((option) => textOf(option.value));
  if (before.length !== after.length) {
    return inLayout(now, name, (box) => (after.includes(textOf(box.option)) ? box : null));
  }
  return inLayout(now, name, (box) => {
    const at = before.indexOf(textOf(box.option));
    return at < 0 || before[at] === after[at] ? box : { ...box, option: after[at] as string };
  });
}

export interface NewDesign {
  readonly key: string;
  readonly label: string;
  readonly collection: string;
  readonly signer: string;
  readonly statement: string;
  readonly fieldLabel: string;
  readonly signatureLabel: string;
  readonly dateLabel: string;
}

/** What **Design a form** creates (R22): it saves as it is. */
export function newDesign({ statement, fieldLabel, signatureLabel, dateLabel, ...item }: NewDesign): JsonObject {
  const name = fieldName(fieldLabel, new Set());
  const line = (text: string): JsonObject => ({ type: 'paragraph', content: [words(text)] });
  return {
    ...item,
    active: false,
    fields: [{ name, label: fieldLabel, type: 'text' }],
    signature: { statement },
    layout: {
      body: [
        { type: 'heading', level: 1, content: [words(item.label)] },
        line(fieldLabel),
        { type: 'answer', field: name, height: 7, border: 'box' },
        { type: 'paragraph', content: [{ type: 'statement' }] },
        line(signatureLabel),
        { type: 'signature', height: 15 },
        line(dateLabel),
        { type: 'signedOn', height: 7, width: 50 },
      ],
    },
  };
}
