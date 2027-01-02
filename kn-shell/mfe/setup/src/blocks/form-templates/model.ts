// The form template editor's pure rules (kn-dev spec p6/17 R3, R37, R39): places on a page, the
// PDF's fields as form fields, and a new edition. The draft is the stored item, edited by path
// with the document editor's `model.ts`. A place is in PDF points from the page's top left, on a
// 1-based page.
import { isObject, type Json, type JsonObject, type Path } from '../documents/model.ts';
import { renameBoxes } from './layout.ts';

export const FIELD_TYPES = ['text', 'number', 'money', 'date', 'checkbox', 'choice'] as const;
export type FieldType = (typeof FIELD_TYPES)[number];
export const BORDERS = ['none', 'box', 'comb'] as const;
export const SET_SOURCES = ['answer', 'path', 'value', 'signedAt', 'formDocument'] as const;
export type SetSource = (typeof SET_SOURCES)[number];

export type Place = {
  readonly page: number;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly border?: string;
};

export interface PageSize {
  readonly number: number;
  readonly width: number;
  readonly height: number;
}

export interface PdfBox extends Place {
  readonly border: string;
  readonly onValue: string | null;
}

/** A field of the uploaded PDF, as core's inspection answers it (R27). */
export interface PdfField {
  readonly name: string;
  readonly label: string | null;
  readonly kind: 'text' | 'checkbox' | 'radio' | 'choice' | 'signature' | 'other';
  readonly maxLength: number | null;
  readonly required: boolean;
  readonly readOnly: boolean;
  readonly multiline: boolean;
  readonly options: readonly string[];
  readonly boxes: readonly PdfBox[];
}

export interface Inspection {
  readonly pageCount: number;
  readonly sizes: readonly PageSize[];
  readonly fields: readonly PdfField[];
}

const LABEL_MAX = 200;
const OPTIONS_MAX = 50;
/** The smallest box side, in points. */
const MIN_SIDE = 2;
/** Rounded down, so a clamped box never leaves the page by a rounding error. */
const round = (value: number): number => Math.floor(value * 100 + 1e-6) / 100;
const between = (value: number, min: number, max: number): number => Math.max(min, Math.min(value, max));

export const listOf = (value: Json | undefined): readonly Json[] =>
  Array.isArray(value) ? (value as readonly Json[]) : [];
export const objectsOf = (value: Json | undefined): readonly JsonObject[] => listOf(value).filter(isObject);
export const textOf = (value: Json | undefined): string => (typeof value === 'string' ? value : '');

export function isPlace(value: unknown): value is Place {
  return isObject(value) && ['page', 'x', 'y', 'width', 'height'].every((key) => typeof value[key] === 'number');
}

/** `place` moved and cut so it lies wholly on a page of `size` (R3). */
export function onPage(place: Place, size: PageSize | undefined): Place {
  if (size === undefined) return place;
  const width = round(between(place.width, MIN_SIDE, size.width));
  const height = round(between(place.height, MIN_SIDE, size.height));
  return {
    ...place,
    x: round(between(place.x, 0, size.width - width)),
    y: round(between(place.y, 0, size.height - height)),
    width,
    height,
  };
}

export const movePlace = (place: Place, dx: number, dy: number, size: PageSize | undefined): Place =>
  onPage({ ...place, x: place.x + dx, y: place.y + dy }, size);

/** `place` with its bottom right corner moved; its top left stays. */
export function resizePlace(place: Place, dx: number, dy: number, size: PageSize | undefined): Place {
  const right = size === undefined ? Number.POSITIVE_INFINITY : size.width - place.x;
  const bottom = size === undefined ? Number.POSITIVE_INFINITY : size.height - place.y;
  return onPage(
    {
      ...place,
      width: between(place.width + dx, MIN_SIDE, Math.max(MIN_SIDE, right)),
      height: between(place.height + dy, MIN_SIDE, Math.max(MIN_SIDE, bottom)),
    },
    size,
  );
}

const sizeOf = (inspection: Inspection, page: number): PageSize | undefined =>
  inspection.sizes.find((size) => size.number === page);

/** A PDF box as a place: `border` only when the form draws its own box. */
export function placeOfBox(box: PdfBox, inspection: Inspection): Place {
  const { page, x, y, width, height, border } = box;
  return onPage({ page, x, y, width, height, ...(border === 'none' ? {} : { border }) }, sizeOf(inspection, page));
}

const sameBox = (a: Place, b: Place): boolean =>
  a.page === b.page && (['x', 'y', 'width', 'height'] as const).every((side) => Math.abs(a[side] - b[side]) < 0.05);

function overlap(a: Place, b: Place): number {
  if (a.page !== b.page) return 0;
  const width = Math.min(a.x + a.width, b.x + b.width) - Math.max(a.x, b.x);
  const height = Math.min(a.y + a.height, b.y + b.height) - Math.max(a.y, b.y);
  return width > 0 && height > 0 ? width * height : 0;
}

/** Points between a box the editor places itself and the boxes around it. */
const GAP = 2;
const STEP = 4;

/** `place`, or the nearest spot of its size on its page that lies on none of `taken` (R37). */
export function freePlace(place: Place, taken: readonly Place[], size: PageSize | undefined): Place {
  const start = onPage(place, size);
  const others = taken.filter((other) => other.page === start.page);
  const free = (at: Place) => {
    const wide = { ...at, x: at.x - GAP, y: at.y - GAP, width: at.width + 2 * GAP, height: at.height + 2 * GAP };
    return others.every((other) => overlap(wide, other) === 0);
  };
  if (size === undefined || free(start)) return start;
  let best: Place | undefined;
  let nearest = Number.POSITIVE_INFINITY;
  for (let y = 0; y <= size.height - start.height; y += STEP) {
    for (let x = 0; x <= size.width - start.width; x += STEP) {
      const distance = (x - start.x) ** 2 + (y - start.y) ** 2;
      if (distance >= nearest || !free({ ...start, x, y })) continue;
      best = { ...start, x, y };
      nearest = distance;
    }
  }
  // A full page has no such spot: the admin moves the box.
  return best ?? start;
}

/** Every box of the PDF a person can see. */
export const pdfBoxes = (inspection: Inspection): readonly Place[] => inspection.fields.flatMap(visible);

/** The index of the box `place` lies on most, or -1. */
function bestBox(place: Place, boxes: readonly Place[]): number {
  let best = -1;
  let most = 0;
  boxes.forEach((box, index) => {
    const area = overlap(place, box);
    if (area > most) {
      best = index;
      most = area;
    }
  });
  return best;
}

/** The last part of a PDF field's name as words: `form[0].page1[0].f1_01[0]` → `f1 01`. */
export function fallbackLabel(pdfName: string): string {
  const last = pdfName.split('.').at(-1) ?? pdfName;
  const words = last
    .replace(/\[\d+\]$/, '')
    .replace(/[^\p{L}\p{N}]+/gu, ' ')
    .trim();
  return (words === '' ? pdfName : words).slice(0, LABEL_MAX);
}

/** The PDF's own tooltip, else its field name as words. */
export function pdfLabel(pdf: PdfField): string {
  const tip = pdf.label?.trim() ?? '';
  return tip === '' ? fallbackLabel(pdf.name) : tip.slice(0, LABEL_MAX);
}

/** Whether a field's label is only its PDF name: the admin writes one the signer understands. */
export const needsLabel = (field: JsonObject): boolean =>
  textOf(field.label).trim() === '' ||
  (typeof field.pdfField === 'string' && field.label === fallbackLabel(field.pdfField));

export const FIELD_NAME = /^[a-z][a-zA-Z0-9]{0,62}$/;

/** A field name made from a label, unlike every name in `taken`. */
export function fieldName(label: string, taken: ReadonlySet<string>): string {
  const words = label
    .normalize('NFKD')
    .replace(/\p{M}+/gu, '')
    .split(/[^a-zA-Z0-9]+/)
    .filter((word) => word !== '')
    .map((word) => word.toLowerCase());
  const start = words.findIndex((word) => /^[a-z]/.test(word));
  const base = (start < 0 ? ['field'] : words.slice(start, start + 4))
    .map((word, index) => (index === 0 ? word : word.charAt(0).toUpperCase() + word.slice(1)))
    .join('')
    .slice(0, 58);
  let name = base;
  for (let n = 2; taken.has(name); n += 1) name = `${base}${n}`;
  return name;
}

export const namesOf = (item: JsonObject): Set<string> =>
  new Set(objectsOf(item.fields).map((field) => textOf(field.name)));

/** The boxes a person can see: a hidden PDF field has an empty one. */
const visible = (pdf: PdfField): readonly PdfBox[] => pdf.boxes.filter((box) => box.width > 0 && box.height > 0);

/** A box with the option value it stands for. */
interface OptionBox extends PdfBox {
  readonly onValue: string;
}

/** Boxes as options with distinct values: a repeated value is the same option drawn twice. */
function optionBoxes(boxes: readonly PdfBox[]): readonly OptionBox[] {
  const found = new Map<string, OptionBox>();
  boxes.forEach((box, index) => {
    const onValue = (box.onValue ?? String(index + 1)).slice(0, 100) || String(index + 1);
    if (!found.has(onValue)) found.set(onValue, { ...box, onValue });
  });
  return [...found.values()].slice(0, OPTIONS_MAX);
}

/** Checkboxes that look like one "choose one" question (R37); the admin confirms it. */
export interface CheckboxGroup {
  readonly key: string;
  readonly members: readonly PdfField[];
}

/** Checkboxes whose names differ only in their last index and whose on values all differ. */
export function checkboxGroups(inspection: Inspection): readonly CheckboxGroup[] {
  const groups = new Map<string, PdfField[]>();
  for (const pdf of inspection.fields) {
    const match = /^(.*?)(\d+)(\D*)$/s.exec(pdf.name);
    if (pdf.kind !== 'checkbox' || visible(pdf).length !== 1 || match === null) continue;
    const key = `${match[1]}#${match[3]}`;
    groups.set(key, [...(groups.get(key) ?? []), pdf]);
  }
  return [...groups]
    .filter(([, members]) => {
      const values = members.map((pdf) => visible(pdf)[0]?.onValue ?? null);
      return (
        members.length >= 2 &&
        members.length <= OPTIONS_MAX &&
        !values.includes(null) &&
        new Set(values).size === members.length
      );
    })
    .map(([key, members]) => ({ key, members }));
}

const groupOf = (inspection: Inspection, pdfName: string): CheckboxGroup | undefined =>
  checkboxGroups(inspection).find((group) => group.members.some((pdf) => pdf.name === pdfName));

function choiceField(
  pdfName: string,
  label: string,
  required: boolean,
  options: readonly { readonly box: OptionBox; readonly label: string }[],
  inspection: Inspection,
  taken: ReadonlySet<string>,
): JsonObject {
  return {
    name: fieldName(label, taken),
    label,
    type: 'choice',
    pdfField: pdfName,
    ...(required ? { required: true } : {}),
    options: options.map(({ box, label: text }) => ({
      value: box.onValue,
      label: text,
      place: placeOfBox(box, inspection),
    })),
  };
}

/** One box of the PDF that no form field covers yet. A radio field is one, with all its boxes. */
export interface Unmapped {
  readonly key: string;
  readonly pdf: PdfField;
  readonly box: PdfBox;
}

/** The PDF names a form field covers: a choice made of checkboxes covers each of them. */
function coveredNames(field: JsonObject, inspection: Inspection): readonly string[] {
  const name = textOf(field.pdfField);
  if (name === '') return [];
  const group = field.type === 'choice' ? groupOf(inspection, name) : undefined;
  return group === undefined ? [name] : group.members.map((pdf) => pdf.name);
}

/** Every box of the PDF no form field covers, in the PDF's order (R37). */
export function unmapped(item: JsonObject, inspection: Inspection): readonly Unmapped[] {
  const covering = new Map<string, JsonObject[]>();
  for (const field of objectsOf(item.fields)) {
    for (const name of coveredNames(field, inspection)) covering.set(name, [...(covering.get(name) ?? []), field]);
  }
  return inspection.fields.flatMap((pdf): Unmapped[] => {
    const boxes = visible(pdf);
    const [first] = boxes;
    if (pdf.kind === 'other' || first === undefined) return [];
    const fields = covering.get(pdf.name) ?? [];
    if (pdf.kind === 'radio' || fields.some((field) => field.type === 'choice')) {
      return fields.length > 0 ? [] : [{ key: pdf.name, pdf, box: first }];
    }
    if (pdf.kind === 'signature') {
      const signature = isObject(item.signature) ? item.signature.place : undefined;
      return isPlace(signature) && bestBox(signature, boxes) >= 0 ? [] : [{ key: pdf.name, pdf, box: first }];
    }
    // One PDF field can be drawn in several places: each needs a form field of its own.
    const left = boxes.map((box, index) => ({ key: index === 0 ? pdf.name : `${pdf.name}#${index}`, pdf, box }));
    for (const field of fields) {
      const at = isPlace(field.place)
        ? bestBox(
            field.place,
            left.map((entry) => entry.box),
          )
        : -1;
      left.splice(Math.max(at, 0), 1);
    }
    return left;
  });
}

/** The unmapped boxes on one page. */
export const onPageOnly = (entries: readonly Unmapped[], page: number): readonly Unmapped[] =>
  entries.filter((entry) => entry.box.page === page);

/** The page a group's checkboxes start on. */
export const pageOfGroup = (group: CheckboxGroup): number | undefined =>
  group.members.flatMap((pdf) => visible(pdf))[0]?.page;

/** The checkbox groups still to offer: neither made a choice nor turned down. */
export function choiceOffers(
  item: JsonObject,
  inspection: Inspection,
  declined: ReadonlySet<string>,
): readonly CheckboxGroup[] {
  const choices = new Set(
    objectsOf(item.fields)
      .filter((field) => field.type === 'choice')
      .flatMap((field) => coveredNames(field, inspection)),
  );
  return checkboxGroups(inspection).filter(
    (group) => !declined.has(group.key) && !group.members.some((pdf) => choices.has(pdf.name)),
  );
}

/** A new form field over one unmapped box: its name, label, type and place from the PDF. */
export function fieldOf(entry: Unmapped, inspection: Inspection, taken: ReadonlySet<string>): JsonObject {
  const { pdf, box } = entry;
  const label = pdfLabel(pdf);
  if (pdf.kind === 'radio') {
    const boxes = optionBoxes(visible(pdf));
    if (boxes.length >= 2) {
      const options = boxes.map((option) => ({ box: option, label: option.onValue }));
      return choiceField(pdf.name, label, pdf.required, options, inspection, taken);
    }
  }
  const place = placeOfBox(box, inspection);
  const checkbox = pdf.kind === 'checkbox' || pdf.kind === 'radio';
  return {
    name: fieldName(label, taken),
    label,
    type: checkbox ? 'checkbox' : 'text',
    pdfField: pdf.name,
    place,
    ...(pdf.required ? { required: true } : {}),
    ...(checkbox || pdf.maxLength === null || pdf.maxLength < 1 ? {} : { maxLength: Math.min(pdf.maxLength, 10_000) }),
    ...(!checkbox && pdf.multiline ? { lines: between(Math.floor(place.height / 12), 2, 100) } : {}),
  };
}

/** `item` with `field` added where the PDF has it, so the form reads in the PDF's order. */
export function addField(
  item: JsonObject,
  field: JsonObject,
  inspection?: Inspection,
): { readonly item: JsonObject; readonly index: number } {
  const fields = listOf(item.fields);
  const order = (value: Json): number =>
    isObject(value) && typeof value.pdfField === 'string'
      ? (inspection?.fields.findIndex((pdf) => pdf.name === value.pdfField) ?? -1)
      : -1;
  const own = order(field);
  const after = own < 0 ? -1 : fields.findIndex((other) => order(other) > own);
  const index = after < 0 ? fields.length : after;
  return { item: { ...item, fields: [...fields.slice(0, index), field, ...fields.slice(index)] }, index };
}

/** Every unmapped box as a form field, but the checkboxes still offered as one choice. */
export function addAll(
  item: JsonObject,
  inspection: Inspection,
  entries: readonly Unmapped[],
  offers: readonly CheckboxGroup[],
): JsonObject {
  const offered = new Set(offers.flatMap((group) => group.members.map((pdf) => pdf.name)));
  return entries
    .filter((entry) => entry.pdf.kind !== 'signature' && !offered.has(entry.pdf.name))
    .reduce((current, entry) => addField(current, fieldOf(entry, inspection, namesOf(current)), inspection).item, item);
}

/** The confirmed offer (R37): one choice in place of the group's checkboxes. */
export function makeChoice(
  item: JsonObject,
  group: CheckboxGroup,
  inspection: Inspection,
): { readonly item: JsonObject; readonly index: number } {
  const names = new Set(group.members.map((pdf) => pdf.name));
  const rest = {
    ...item,
    fields: listOf(item.fields).filter((field) => !(isObject(field) && names.has(textOf(field.pdfField)))),
  };
  const [first] = group.members;
  if (first === undefined) return { item, index: -1 };
  const options = group.members.flatMap((pdf) =>
    optionBoxes(visible(pdf)).map((box) => ({ box, label: pdfLabel(pdf) })),
  );
  const required = group.members.some((pdf) => pdf.required);
  // The checkboxes' own labels are the options', so the question starts as the PDF's name.
  const label = fallbackLabel(first.name);
  return addField(rest, choiceField(first.name, label, required, options, inspection, namesOf(rest)), inspection);
}

/** A field drawn by hand, or added with the keyboard. */
export function blankField(place: Place, label: string, taken: ReadonlySet<string>): JsonObject {
  return { name: fieldName(label, taken), label, type: 'text', place };
}

/** What each type may carry besides the members every field has (form-template.v1). */
const OWN_MEMBERS: Readonly<Record<FieldType, readonly string[]>> = {
  text: ['maxLength', 'pattern', 'lines'],
  number: ['min', 'max', 'decimals'],
  money: ['min', 'max', 'decimals'],
  date: ['min', 'max'],
  checkbox: [],
  choice: [],
};
const TYPED = [...new Set(Object.values(OWN_MEMBERS).flat()), 'format', 'labels'];

/** What a field starts with when it becomes `money`: two decimals, at the end of its box (R37). */
const MONEY = { format: { kind: 'number', digits: 6, minDigits: 2 }, align: 'end' } as const;

/** `field` as `type`: members the type cannot have go, and its boxes become options or the reverse. */
export function withType(
  field: JsonObject,
  type: FieldType,
  size: PageSize | undefined,
  /** False in a layout, whose blocks hold the boxes. */
  places = true,
): JsonObject {
  const was = field.type;
  if (was === type) return field;
  const numeric = (value: Json | undefined) => value === 'number' || value === 'money';
  const keep = numeric(was) && numeric(type) ? OWN_MEMBERS[type] : [];
  const next: Record<string, Json> = {};
  for (const [key, value] of Object.entries(field)) {
    if (!TYPED.includes(key) || keep.includes(key)) next[key] = value;
  }
  next.type = type;
  if (type === 'money') {
    next.format = MONEY.format;
    next.align ??= MONEY.align;
  } else if (was === 'money' && !numeric(type) && next.align === MONEY.align) {
    // Only a number keeps the alignment `money` starts with.
    delete next.align;
  }
  if (type === 'choice') {
    const place = isPlace(field.place) ? field.place : { page: 1, x: 0, y: 0, width: 10, height: 10 };
    delete next.place;
    const at = (given: Place) => (places ? { place: given } : {});
    next.options = [
      { value: '1', label: '1', ...at(place) },
      { value: '2', label: '2', ...at(movePlace(place, 0, place.height + 4, size)) },
    ];
  } else if (was === 'choice') {
    const place = objectsOf(field.options)[0]?.place;
    delete next.options;
    if (places) next.place = place ?? { page: 1, x: 0, y: 0, width: 100, height: 14 };
  }
  return next;
}

function renameInCondition(value: Json | undefined, from: string, to: string): Json {
  if (Array.isArray(value)) return (value as readonly Json[]).map((child) => renameInCondition(child, from, to));
  if (!isObject(value)) return value ?? null;
  if (value.path === from) return { ...value, path: to };
  return Object.fromEntries(
    Object.entries(value).map(([key, child]) => [
      key,
      key === 'all' || key === 'any' || key === 'not' ? renameInCondition(child, from, to) : child,
    ]),
  );
}

/** `item` with field `index` renamed, in the rules, the writes and the boxes that name it too. */
export function renameField(item: JsonObject, index: number, to: string): JsonObject {
  const fields = listOf(item.fields);
  const field = fields[index];
  if (!isObject(field)) return item;
  const from = textOf(field.name);
  const next: Record<string, Json> = {
    ...item,
    fields: fields.map((other, at) => (at === index ? { ...field, name: to } : other)),
  };
  if (Array.isArray(item.rules)) {
    next.rules = objectsOf(item.rules).map((rule) => ({
      ...rule,
      ...(rule.field === from ? { field: to } : {}),
      when: renameInCondition(rule.when, from, to),
    }));
  }
  if (Array.isArray(item.writes)) {
    next.writes = objectsOf(item.writes).map((write) => ({
      ...write,
      set: Object.fromEntries(
        Object.entries(isObject(write.set) ? write.set : {}).map(([target, source]) => [
          target,
          isObject(source) && source.answer === from ? { answer: to } : source,
        ]),
      ),
    }));
  }
  return renameBoxes(next, from, to);
}

/** A box of the form: a field's, an option's, the signature's or the date's. */
export interface FormBox {
  readonly path: Path;
  readonly place: Place;
  readonly kind: 'field' | 'option' | 'signature' | 'date';
  readonly label: string;
}

export function boxesOf(item: JsonObject): readonly FormBox[] {
  const boxes = listOf(item.fields).flatMap((field, index): FormBox[] => {
    if (!isObject(field)) return [];
    const label = textOf(field.label) || textOf(field.name);
    if (field.type === 'choice') {
      return listOf(field.options).flatMap((option, at): FormBox[] =>
        isObject(option) && isPlace(option.place)
          ? [
              {
                path: ['fields', index, 'options', at, 'place'],
                place: option.place,
                kind: 'option',
                label: `${label}: ${textOf(option.label)}`,
              },
            ]
          : [],
      );
    }
    return isPlace(field.place) ? [{ path: ['fields', index, 'place'], place: field.place, kind: 'field', label }] : [];
  });
  const signature = isObject(item.signature) ? item.signature : {};
  return [
    ...boxes,
    ...(isPlace(signature.place)
      ? [{ path: ['signature', 'place'], place: signature.place, kind: 'signature' as const, label: '' }]
      : []),
    ...(isPlace(signature.datePlace)
      ? [{ path: ['signature', 'datePlace'], place: signature.datePlace, kind: 'date' as const, label: '' }]
      : []),
  ];
}

export interface Edition {
  readonly item: JsonObject;
  /**
   * The boxes the admin has to look at, as the draft's own `place` objects: editing a box makes a
   * new object, so a box the admin placed is no longer marked.
   */
  readonly check: ReadonlySet<Place>;
  /** The fields whose PDF field the new file no longer has, as they were. */
  readonly gone: readonly JsonObject[];
}

/**
 * The draft over a new PDF (R39): a field whose PDF field name still exists goes to its new box,
 * one whose name is gone is taken out and listed. Every changed box is marked, and so is each box
 * with no PDF field to follow (drawn by hand, the signature, the date).
 */
export function newEdition(item: JsonObject, before: Inspection | null, after: Inspection, source: string): Edition {
  const check = new Set<Place>();
  const gone: JsonObject[] = [];
  const byName = (inspection: Inspection | null, name: string) =>
    inspection?.fields.find((pdf) => pdf.name === name && visible(pdf).length > 0);
  const mark = (place: Place): Place => {
    check.add(place);
    return place;
  };
  /** `place` on `to`, the box that was `from`; as it is when the PDF's box did not move. */
  const follow = (place: Place, from: PdfBox | undefined, to: PdfBox): Place => {
    const next = placeOfBox(to, after);
    if (sameBox(place, next) || (from !== undefined && before !== null && sameBox(placeOfBox(from, before), next))) {
      return place;
    }
    return mark(place.border === undefined ? next : { ...next, border: place.border });
  };
  const choices = (inspection: Inspection | null, name: string): readonly OptionBox[] => {
    const pdf = byName(inspection, name);
    if (inspection === null || pdf === undefined) return [];
    if (pdf.kind === 'radio') return optionBoxes(visible(pdf));
    return (groupOf(inspection, name)?.members ?? [pdf]).flatMap((member) => optionBoxes(visible(member)));
  };
  const fields = listOf(item.fields).flatMap((field): Json[] => {
    if (!isObject(field)) return [field];
    const name = textOf(field.pdfField);
    const pdf = byName(after, name);
    if (name !== '' && pdf === undefined) {
      gone.push(field);
      return [];
    }
    if (field.type === 'choice') {
      const old = choices(before, name);
      const now = choices(after, name);
      const options = objectsOf(field.options).map((option) => {
        if (!isPlace(option.place)) return option;
        // The stored value may be the admin's own: the box it lay on tells which option it is.
        const from = old[bestBox(option.place, old)];
        const to = now.find((box) => box.onValue === (from?.onValue ?? option.value));
        return { ...option, place: to === undefined ? mark(option.place) : follow(option.place, from, to) };
      });
      return [{ ...field, options }];
    }
    if (!isPlace(field.place)) return [field];
    if (pdf === undefined) {
      mark(field.place);
      return [field];
    }
    const old = byName(before, name);
    const oldBoxes = old === undefined ? [] : visible(old);
    const at = Math.max(bestBox(field.place, oldBoxes), 0);
    const to = visible(pdf)[at];
    if (to === undefined) {
      gone.push(field);
      return [];
    }
    return [{ ...field, place: follow(field.place, oldBoxes[at], to) }];
  });
  const signature = isObject(item.signature) ? item.signature : {};
  for (const place of [signature.place, signature.datePlace]) if (isPlace(place)) mark(place);
  return { item: { ...item, source, fields }, check, gone };
}

/** The item's members `form-template.v1` has: what a copy and a preview send. */
const MEMBERS = [
  'key',
  'label',
  'description',
  'collection',
  'active',
  'source',
  'layout',
  'signer',
  'permission',
  'readPermission',
  'availableFrom',
  'availableUntil',
  'keepDays',
  'fileName',
  'locale',
  'timeZone',
  'fields',
  'rules',
  'signature',
  'runAs',
  'writes',
];

/** `item` as the contract takes it: its own members, unset ones left out. */
export function definitionOf(item: JsonObject): JsonObject {
  return Object.fromEntries(
    MEMBERS.flatMap((key) => {
      const value = item[key];
      return value === undefined || value === null ? [] : [[key, value]];
    }),
  );
}

/** A copy for the next edition (R39): inactive, under its own key and availability window. */
export function copyOf(
  item: JsonObject,
  next: { readonly key: string; readonly label: string; readonly from: string; readonly until: string },
): JsonObject {
  const { availableFrom: _from, availableUntil: _until, ...rest } = definitionOf(item);
  return {
    ...rest,
    key: next.key,
    label: next.label,
    active: false,
    ...(next.from === '' ? {} : { availableFrom: next.from }),
    ...(next.until === '' ? {} : { availableUntil: next.until }),
  };
}

/** What an unfinished write can lack: each is a message under `setup.forms.unfinished.`. */
export const MISSING = ['collection', 'fields', 'answer', 'path'] as const;

/** A record a signature creates, or one field of it, that the admin has not finished (R22). */
export interface Unfinished {
  readonly path: Path;
  readonly record: number;
  readonly collection: string;
  readonly field?: string;
  readonly missing: (typeof MISSING)[number];
}

/** What is still to be chosen in `item`'s writes. */
export function unfinishedWrites(item: JsonObject): readonly Unfinished[] {
  return listOf(item.writes).flatMap((write, index): Unfinished[] => {
    if (!isObject(write)) return [];
    const of = { record: index + 1, collection: textOf(write.collection) };
    if (of.collection === '') return [{ ...of, path: ['writes', index, 'collection'], missing: 'collection' }];
    const set = Object.entries(isObject(write.set) ? write.set : {});
    if (set.length === 0) return [{ ...of, path: ['writes', index, 'set'], missing: 'fields' }];
    return set.flatMap(([field, source]): Unfinished[] => {
      const missing = (['answer', 'path'] as const).find((kind) => isObject(source) && source[kind] === '');
      return missing === undefined ? [] : [{ ...of, field, path: ['writes', index, 'set', field], missing }];
    });
  });
}

export interface NewForm {
  readonly key: string;
  readonly label: string;
  readonly collection: string;
  readonly signer: string;
  readonly source: string;
  /** The statement and the placeholder field's label, in the admin's language. */
  readonly statement: string;
  readonly fieldLabel: string;
}

/**
 * A new template's attributes (R36): inactive, over the uploaded PDF. The contract needs a field
 * and a signature place, so it starts with the PDF's first plain field and its signature field, or
 * boxes on the first page; the editor lists the PDF's other fields as not on the form yet.
 */
export function newForm(form: NewForm, inspection: Inspection): JsonObject {
  const { key, label, collection, signer, source, statement, fieldLabel } = form;
  const size = sizeOf(inspection, 1);
  const entries = unmapped({}, inspection);
  const offered = new Set(checkboxGroups(inspection).flatMap((group) => group.members.map((pdf) => pdf.name)));
  const first =
    entries.find((entry) => entry.pdf.kind === 'text') ??
    entries.find((entry) => entry.pdf.kind !== 'signature' && !offered.has(entry.pdf.name));
  const signature = entries.find((entry) => entry.pdf.kind === 'signature');
  const bottom = (size?.height ?? 792) - 60;
  return {
    key,
    label,
    collection,
    active: false,
    source,
    signer,
    fields: [
      first === undefined
        ? blankField(onPage({ page: 1, x: 40, y: 40, width: 150, height: 16 }, size), fieldLabel, new Set())
        : fieldOf(first, inspection, new Set()),
    ],
    signature: {
      statement,
      place:
        signature === undefined
          ? freePlace({ page: 1, x: 40, y: bottom, width: 200, height: 24 }, pdfBoxes(inspection), size)
          : placeOfBox(signature.box, inspection),
    },
  };
}

/** A short stable name for a PDF, for the inspection's cache key: never the megabytes themselves. */
export function fingerprint(source: string): string {
  let a = 0x811c9dc5;
  let b = 0x01000193;
  for (let i = 0; i < source.length; i += 1) {
    const code = source.charCodeAt(i);
    a = Math.imul(a ^ code, 0x01000193);
    b = Math.imul(b ^ code, 0x5bd1e995) + 1;
  }
  return `${source.length}-${(a >>> 0).toString(36)}-${(b >>> 0).toString(36)}`;
}
