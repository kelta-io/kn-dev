// The document template editor's pure rules (kn-dev spec p6/12 C4, C32): the block tree as
// kn-protocol's `document-template.v1` stores it, edited by path. The tree is the stored format:
// nothing here keeps an editor-only shape, so a load and a save round-trip every member, unknown
// ones included.

export type Json = null | boolean | number | string | readonly Json[] | { readonly [key: string]: Json };
export type JsonObject = { readonly [key: string]: Json };

/** A member path from the template item's root: `['body', 0, 'columns', 1, 'blocks', 0]`. */
export type Path = readonly (string | number)[];

/** The block types of C4 and, `grid`, of spec p6/18 R1, in palette order. */
export const BLOCK_TYPES = [
  'heading',
  'paragraph',
  'list',
  'fields',
  'table',
  'columns',
  'grid',
  'image',
  'richText',
  'if',
  'spacer',
  'divider',
  'pageBreak',
] as const;
export type BlockType = (typeof BLOCK_TYPES)[number];

/** The inline types of C4 and of spec p6/18 R7 and R8, in the inline editor's order. */
export const INLINE_TYPES = [
  'text',
  'field',
  'pageNumber',
  'pageCount',
  'generatedAt',
  'lineBreak',
  'checkbox',
  'leader',
] as const;
export type InlineType = (typeof INLINE_TYPES)[number];
/** What a document's name is made of (C22). */
export const FILE_NAME_INLINES: readonly InlineType[] = ['text', 'field'];

export const REGIONS = ['header', 'body', 'footer'] as const;
export type Region = (typeof REGIONS)[number];

export const MARKS = ['bold', 'italic', 'underline', 'strike'] as const;
export const PAGE_SIZES = ['A4', 'A3', 'A5', 'LETTER', 'LEGAL'] as const;
export const FONTS = ['noto-sans', 'noto-serif', 'noto-sans-mono', 'arimo'] as const;
export const OPERATORS = ['eq', 'ne', 'gt', 'gte', 'lt', 'lte', 'in', 'isNull', 'isNotNull', 'contains'] as const;
export const FORMAT_STYLES = ['decimal', 'percent', 'currency', 'date', 'datetime', 'time', 'boolean'] as const;

/** The page size in millimetres, portrait (ISO 216 and ANSI). */
export const PAGE_MM: Readonly<Record<(typeof PAGE_SIZES)[number], readonly [number, number]>> = {
  A3: [297, 420],
  A4: [210, 297],
  A5: [148, 210],
  LETTER: [215.9, 279.4],
  LEGAL: [215.9, 355.6],
};

export const isObject = (value: unknown): value is JsonObject =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

const text = (value: string): JsonObject => ({ type: 'text', text: value });

/** The longest key segment `document-templates.key` takes. */
const KEY_MAX = 63;

/** A template key made from its name: lower case, accents dropped, words joined by hyphens. */
export function deriveKey(name: string): string {
  return name
    .normalize('NFKD')
    .replace(/\p{M}+/gu, '')
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^[^a-z]+/, '')
    .slice(0, KEY_MAX)
    .replace(/-+$/, '');
}

/** A new template's attributes: inactive, its body one paragraph holding its name (spec p6/17 R36). */
export function newTemplate(label: string, collection: string, key: string): JsonObject {
  return { key, label, collection, active: false, body: [{ type: 'paragraph', content: [text(label)] }] };
}

/** A new block of `type`, valid as it is except where a choice must be made (a path, an asset). */
export function newBlock(type: BlockType): JsonObject {
  switch (type) {
    case 'heading':
      return { type, level: 1, content: [text('Heading')] };
    case 'paragraph':
      return { type, content: [text('Text')] };
    case 'list':
      return { type, ordered: false, items: [{ content: [text('Item')] }] };
    case 'fields':
      return { type, columns: 2, rows: [{ label: [text('Label')], value: [] }] };
    case 'table':
      return { type, source: '', columns: [{ header: [text('Column')], cell: [] }] };
    case 'columns':
      return { type, columns: [{ blocks: [] }, { blocks: [] }] };
    case 'grid':
      return {
        type,
        columns: [{ fr: 1 }, { fr: 1 }],
        rows: [{ cells: [{ blocks: [] }, { blocks: [] }] }, { cells: [{ blocks: [] }, { blocks: [] }] }],
      };
    case 'image':
      return { type, asset: '' };
    case 'richText':
      return { type, path: '' };
    case 'if':
      // biome-ignore lint/suspicious/noThenProperty: `then` is the stored format's member (document-template.v1).
      return { type, when: { path: '', op: 'isNotNull' }, then: [] };
    case 'spacer':
      return { type, height: 5 };
    case 'divider':
    case 'pageBreak':
      return { type };
  }
}

export function newInline(type: InlineType): JsonObject {
  switch (type) {
    case 'text':
      return text('Text');
    case 'field':
      return { type, path: '' };
    case 'checkbox':
      return { type, when: { path: '', op: 'isNotNull' } };
    default:
      return { type };
  }
}

export function getAt(root: Json, path: Path): Json | undefined {
  let at: Json | undefined = root;
  for (const key of path) {
    if (typeof key === 'number') {
      at = Array.isArray(at) ? (at as readonly Json[])[key] : undefined;
    } else {
      at = isObject(at) ? at[key] : undefined;
    }
    if (at === undefined) return undefined;
  }
  return at;
}

/** `root` with the value at `path` replaced (`undefined` removes an object member). */
export function setAt(root: Json, path: Path, value: Json | undefined): Json {
  if (path.length === 0) {
    return value ?? null;
  }
  const [key, ...rest] = path;
  if (typeof key === 'number') {
    const list = Array.isArray(root) ? [...(root as readonly Json[])] : [];
    const next = setAt(list[key] ?? null, rest, value);
    list[key] = next;
    return list;
  }
  const object: Record<string, Json> = isObject(root) ? { ...root } : {};
  if (rest.length === 0 && value === undefined) {
    delete object[key as string];
    return object;
  }
  object[key as string] = setAt(object[key as string] ?? null, rest, value);
  return object;
}

/** `root` with `value` inserted into the list at `listPath`, at `index` (default the end). */
export function insertAt(root: Json, listPath: Path, value: Json, index?: number): Json {
  const list = [...((getAt(root, listPath) as readonly Json[] | undefined) ?? [])];
  list.splice(index ?? list.length, 0, value);
  return setAt(root, listPath, list);
}

/** `root` without the list element at `path`. */
export function removeAt(root: Json, path: Path): Json {
  const index = path[path.length - 1];
  if (typeof index !== 'number') return setAt(root, path, undefined);
  const listPath = path.slice(0, -1);
  const list = [...((getAt(root, listPath) as readonly Json[] | undefined) ?? [])];
  list.splice(index, 1);
  return setAt(root, listPath, list);
}

/** `root` with the list element at `path` moved by `delta` (no move past either end). */
export function moveAt(root: Json, path: Path, delta: number): Json {
  const index = path[path.length - 1];
  if (typeof index !== 'number') return root;
  const listPath = path.slice(0, -1);
  const list = [...((getAt(root, listPath) as readonly Json[] | undefined) ?? [])];
  const to = index + delta;
  if (to < 0 || to >= list.length) return root;
  const [item] = list.splice(index, 1);
  list.splice(to, 0, item ?? null);
  return setAt(root, listPath, list);
}

/** The JSON Pointer of `path`, relative to the item: `/body/0/content/1`. */
export function pointerOf(path: Path): string {
  return path.map((key) => `/${String(key).replaceAll('~', '~0').replaceAll('/', '~1')}`).join('');
}

/** An error's or a preview value's pointer, relative to the item (the API's prefixes dropped). */
export function itemPointer(pointer: string): string {
  for (const prefix of ['/data/attributes/definition', '/data/attributes']) {
    if (pointer === prefix) return '';
    if (pointer.startsWith(`${prefix}/`)) return pointer.slice(prefix.length);
  }
  return pointer;
}

/** Whether `pointer` is at `path` or inside it. */
export function within(pointer: string, path: Path): boolean {
  const at = pointerOf(path);
  return pointer === at || pointer.startsWith(`${at}/`);
}

/** A block list a block holds: its path and its label's message key and values. */
export interface ChildList {
  readonly path: Path;
  readonly label: string;
  readonly values?: Readonly<Record<string, number>>;
}

/** The block lists a block holds. A grid's are its cells', in reading order. */
export function childLists(block: JsonObject, path: Path): readonly ChildList[] {
  if (block.type === 'grid' && Array.isArray(block.rows)) {
    return (block.rows as readonly Json[]).flatMap((row, r) =>
      ((isObject(row) ? (row.cells as readonly Json[] | undefined) : undefined) ?? []).map((_, c) => ({
        path: [...path, 'rows', r, 'cells', c, 'blocks'],
        label: 'setup.documents.grid.cellBlocks',
        values: { row: r + 1, cell: c + 1 },
      })),
    );
  }
  if (block.type === 'columns' && Array.isArray(block.columns)) {
    return (block.columns as readonly Json[]).map((_, index) => ({
      path: [...path, 'columns', index, 'blocks'],
      label: 'setup.documents.column',
    }));
  }
  if (block.type === 'if') {
    return [
      { path: [...path, 'then'], label: 'setup.documents.then' },
      { path: [...path, 'else'], label: 'setup.documents.else' },
    ];
  }
  return [];
}

/** Every block path of the tree, each region's in order, children after their parent. */
export function blockPaths(item: JsonObject): Path[] {
  const found: Path[] = [];
  const walk = (listPath: Path) => {
    const list = getAt(item, listPath);
    if (!Array.isArray(list)) return;
    (list as readonly Json[]).forEach((block, index) => {
      const path = [...listPath, index];
      found.push(path);
      if (isObject(block)) {
        for (const child of childLists(block, path)) walk(child.path);
      }
    });
  };
  for (const region of REGIONS) walk([region]);
  return found;
}

/** The attributes that differ from `saved`: the save's `PATCH` sends only these. */
export function changedMembers(draft: JsonObject, saved: JsonObject): JsonObject {
  const changed: Record<string, Json> = {};
  for (const key of new Set([...Object.keys(draft), ...Object.keys(saved)])) {
    if (key === 'key') continue;
    // Plain values are never serialized: a form template's `source` is megabytes long.
    const [now, was] = [draft[key] ?? null, saved[key] ?? null];
    if (now === was) continue;
    if (typeof now !== 'object' || typeof was !== 'object' || canonical(now) !== canonical(was)) changed[key] = now;
  }
  return changed;
}

/** A deterministic serialization (sorted keys) for comparing two trees. */
export function canonical(value: Json | undefined): string {
  if (value === undefined) return 'undefined';
  if (Array.isArray(value)) return `[${(value as readonly Json[]).map(canonical).join(',')}]`;
  if (isObject(value)) {
    return `{${Object.keys(value)
      .sort()
      .map((key) => `${JSON.stringify(key)}:${canonical(value[key])}`)
      .join(',')}}`;
  }
  return JSON.stringify(value);
}

/** The inline lists of a block (each with its path), for the inline editor and the field hover. */
export function inlineLists(block: JsonObject, path: Path): readonly Path[] {
  switch (block.type) {
    case 'heading':
    case 'paragraph':
      return [[...path, 'content']];
    case 'list':
      return ((block.items as readonly Json[] | undefined) ?? []).map((_, i) => [...path, 'items', i, 'content']);
    case 'fields':
      return ((block.rows as readonly Json[] | undefined) ?? []).flatMap((_, i) => [
        [...path, 'rows', i, 'label'],
        [...path, 'rows', i, 'value'],
      ]);
    default:
      return [];
  }
}

/** The page's size in mm as the canvas draws it, orientation applied. */
export function pageMillimetres(page: Json | undefined): readonly [number, number] {
  const p = isObject(page) ? page : {};
  const size = p.size;
  const [w, h] = isObject(size)
    ? [Number(size.width) || 210, Number(size.height) || 297]
    : (PAGE_MM[(size as (typeof PAGE_SIZES)[number]) ?? 'A4'] ?? PAGE_MM.A4);
  return p.orientation === 'landscape' ? [h, w] : [w, h];
}

export const DEFAULT_MARGIN = { top: 20, right: 20, bottom: 20, left: 20 } as const;
