/**
 * The field binder's rows (kn-dev spec p8/40 §2 C), with no React and no request: which fields a
 * tree shows, how far a relationship opens, what a search and a typed path match, what Tab
 * completes and why a field does not fit. `definitions` holds what the caller may read and has
 * read so far: a collection absent from it is not read yet, null is one that cannot be read.
 */
import type { CollectionSchema, CollectionSchemaField, PrincipalPermissions } from '@kn/sdk';
import { fieldLabel, objectPermission, readableFields } from '../fields.ts';

/** A collection's offered fields, in the order the tree shows them. */
export interface FieldSet {
  readonly collection: string;
  readonly fields: readonly CollectionSchemaField[];
}

export type Definitions = ReadonlyMap<string, FieldSet | null>;

/** Why a field that is shown cannot be picked: a message key's last part and its values. */
export interface Reason {
  readonly key: 'types' | 'reference' | 'link' | 'use';
  readonly types?: readonly string[] | undefined;
  /** A caller's own message key (`use`). */
  readonly message?: string | undefined;
}

export interface Accept {
  /** How many to-one relationships a path may follow. */
  readonly hops: number;
  /** The `field-types` keys that fit; absent: any. */
  readonly types?: readonly string[] | undefined;
  /** Only to-one references fit. */
  readonly reference?: boolean | undefined;
  /** A path may end on a reference below a relationship (a formula reads its id). */
  readonly linkPaths?: boolean | undefined;
  /** A caller's own limit (a sort takes sortable fields): a message key, or null when it fits. */
  readonly refuse?:
    | ((field: CollectionSchemaField, segments: readonly CollectionSchemaField[]) => string | null)
    | undefined;
}

export interface FieldRow {
  /** Unique in a tree: the path, with `@link` for the reference itself inside its open relationship. */
  readonly id: string;
  readonly path: string;
  /** The fields from the root to this one. */
  readonly segments: readonly CollectionSchemaField[];
  readonly field: CollectionSchemaField;
  /** The first child of an open relationship: the reference itself ("Account (link)"). */
  readonly link: boolean;
  /** 1 at the root, as `aria-level`. */
  readonly level: number;
  readonly expandable: boolean;
  readonly expanded: boolean;
  /** An open relationship whose definition is still read. */
  readonly loading: boolean;
  /** Null when it can be picked. */
  readonly reason: Reason | null;
}

export interface Rows {
  readonly rows: readonly FieldRow[];
  /** The collections to read before these rows are whole. */
  readonly needs: readonly string[];
  /** The row a typed path names exactly. */
  readonly exact: FieldRow | null;
}

/** The first search reads at most this many direct targets (R11). */
export const SEARCH_TARGETS = 10;
/** Trees longer than this draw only the rows near the viewport (R38). */
export const WINDOW_FROM = 200;

/** What the caller may be offered of a served definition: nothing hidden, nothing write-only (R14). */
export function fieldSet(schema: CollectionSchema, permissions: PrincipalPermissions): FieldSet | null {
  return objectPermission(permissions, schema.name).canRead
    ? { collection: schema.name, fields: readableFields(schema, permissions) }
    : null;
}

/** The one collection a to-one reference points at. */
export const targetOf = (field: CollectionSchemaField): string | undefined => {
  const target = field.reference?.target;
  return target === undefined || target === '' ? undefined : target;
};

function reasonOf(accept: Accept, segments: readonly CollectionSchemaField[]): Reason | null {
  const field = segments[segments.length - 1] as CollectionSchemaField;
  if (accept.reference === true && targetOf(field) === undefined) return { key: 'reference' };
  if (accept.types !== undefined && !accept.types.includes(field.type)) return { key: 'types', types: accept.types };
  if (segments.length > 1 && targetOf(field) !== undefined && accept.linkPaths !== true) return { key: 'link' };
  const message = accept.refuse?.(field, segments) ?? null;
  return message === null ? null : { key: 'use', message };
}

const pathOf = (segments: readonly CollectionSchemaField[]): string => segments.map((field) => field.name).join('.');

/** Whether the row's relationship opens: a hop is left and its target is not known to be unreadable. */
function opens(accept: Accept, definitions: Definitions, segments: readonly CollectionSchemaField[]): boolean {
  const target = targetOf(segments[segments.length - 1] as CollectionSchemaField);
  return target !== undefined && segments.length <= accept.hops && definitions.get(target) !== null;
}

function rowOf(
  accept: Accept,
  definitions: Definitions,
  segments: readonly CollectionSchemaField[],
  over: Partial<FieldRow> = {},
): FieldRow {
  const path = pathOf(segments);
  return {
    id: path,
    path,
    segments,
    field: segments[segments.length - 1] as CollectionSchemaField,
    link: false,
    level: segments.length,
    expandable: opens(accept, definitions, segments),
    expanded: false,
    loading: false,
    reason: reasonOf(accept, segments),
    ...over,
  };
}

/** The tree: the root's fields in definition order, each open relationship's below it (R9, R10). */
export function treeRows(root: string, definitions: Definitions, accept: Accept, expanded: ReadonlySet<string>): Rows {
  const rows: FieldRow[] = [];
  const needs = new Set<string>();
  const walk = (collection: string, before: readonly CollectionSchemaField[]): void => {
    const set = definitions.get(collection);
    if (set === undefined) needs.add(collection);
    for (const field of set?.fields ?? []) {
      const segments = [...before, field];
      const expandable = opens(accept, definitions, segments);
      const open = expandable && expanded.has(pathOf(segments));
      const target = targetOf(field) ?? '';
      const loading = open && !definitions.has(target);
      rows.push(rowOf(accept, definitions, segments, { expanded: open, loading }));
      if (!open) continue;
      if (reasonOf(accept, segments) === null) {
        rows.push(
          rowOf(accept, definitions, segments, {
            id: `${pathOf(segments)}@link`,
            link: true,
            level: segments.length + 1,
            expandable: false,
          }),
        );
      }
      walk(target, segments);
    }
  };
  walk(root, []);
  return { rows, needs: [...needs], exact: null };
}

const contains = (value: string, needle: string): boolean => value.toLowerCase().includes(needle);

const matches = (field: CollectionSchemaField, needle: string): boolean =>
  contains(fieldLabel(field), needle) || contains(field.name, needle);

/** Fits first, each part in the order found (R13). */
const fitsFirst = (rows: readonly FieldRow[]): readonly FieldRow[] => [
  ...rows.filter((row) => row.reason === null),
  ...rows.filter((row) => row.reason !== null),
];

/**
 * The segments of a typed path, or what stops it: `pending` names the definition to read next,
 * `unknown` a name that is no such field or no relationship.
 */
export type Resolved =
  | { readonly state: 'known'; readonly segments: readonly CollectionSchemaField[] }
  | { readonly state: 'pending'; readonly needs: string }
  | { readonly state: 'unknown' };

export function resolvePath(path: string, root: string, definitions: Definitions): Resolved {
  const segments: CollectionSchemaField[] = [];
  let collection: string | undefined = root;
  for (const name of path.split('.')) {
    if (collection === undefined) return { state: 'unknown' };
    const set = definitions.get(collection);
    if (set === undefined) return { state: 'pending', needs: collection };
    const field = set?.fields.find((candidate) => candidate.name === name);
    if (field === undefined) return { state: 'unknown' };
    segments.push(field);
    collection = targetOf(field);
  }
  return { state: 'known', segments };
}

/** `account.reg`: that relationship's fields, filtered by what follows the last dot (R12). */
function typedRows(query: string, root: string, definitions: Definitions, accept: Accept): Rows | null {
  const dot = query.lastIndexOf('.');
  if (dot < 0) return null;
  const prefix = resolvePath(query.slice(0, dot), root, definitions);
  if (prefix.state === 'unknown') return null;
  if (prefix.state === 'pending') return { rows: [], needs: [prefix.needs], exact: null };
  const { segments } = prefix;
  const target = targetOf(segments[segments.length - 1] as CollectionSchemaField);
  if (target === undefined || segments.length > accept.hops) return null;
  const set = definitions.get(target);
  if (set === undefined) return { rows: [], needs: [target], exact: null };
  const rest = query.slice(dot + 1);
  const rows = (set?.fields ?? [])
    .filter((field) => matches(field, rest.toLowerCase()))
    .map((field) => rowOf(accept, definitions, [...segments, field]));
  return { rows: fitsFirst(rows), needs: [], exact: rows.find((row) => row.field.name === rest) ?? null };
}

/**
 * The matches of a search (R11, R12): a typed path's target, else every field already read whose
 * label or name holds the text, a related one with its whole path. `needs` asks for the direct
 * targets, at most `SEARCH_TARGETS`.
 */
export function searchRows(query: string, root: string, definitions: Definitions, accept: Accept): Rows {
  const wanted = query.trim();
  const typed = typedRows(wanted, root, definitions, accept);
  if (typed !== null) return typed;
  const needle = wanted.toLowerCase();
  const rows: FieldRow[] = [];
  // Breadth first: the collection's own fields before a relationship's.
  let level: readonly { readonly collection: string; readonly before: readonly CollectionSchemaField[] }[] = [
    { collection: root, before: [] },
  ];
  const needs = new Set<string>();
  if (!definitions.has(root)) needs.add(root);
  while (level.length > 0) {
    const next: { readonly collection: string; readonly before: readonly CollectionSchemaField[] }[] = [];
    for (const { collection, before } of level) {
      for (const field of definitions.get(collection)?.fields ?? []) {
        const segments = [...before, field];
        if (matches(field, needle)) rows.push(rowOf(accept, definitions, segments));
        const target = targetOf(field);
        if (target === undefined || !opens(accept, definitions, segments)) continue;
        if (definitions.has(target)) next.push({ collection: target, before: segments });
        else if (before.length === 0 && needs.size < SEARCH_TARGETS) needs.add(target);
      }
    }
    level = next;
  }
  return { rows: fitsFirst(rows), needs: [...needs], exact: rows.find((row) => row.path === wanted) ?? null };
}

/** What Tab puts in the search box: a relationship adds its dot (R12). */
export const completionOf = (row: FieldRow): string => (row.expandable && !row.link ? `${row.path}.` : row.path);

/** `Account › Region`, or null when a segment is not known (R6, R8). */
export function pathLabel(path: string, root: string | null, definitions: Definitions): string | null {
  const resolved = root === null ? null : resolvePath(path, root, definitions);
  return resolved?.state === 'known' ? segmentsLabel(resolved.segments) : null;
}

export const segmentsLabel = (segments: readonly CollectionSchemaField[]): string =>
  segments.map(fieldLabel).join(' › ');

/** The rows to draw of a long tree: those in view and a few around them (R38). */
export function windowOf(
  count: number,
  scrollTop: number,
  height: number,
  rowHeight: number,
): { readonly start: number; readonly end: number } {
  if (count <= WINDOW_FROM) return { start: 0, end: count };
  const around = 10;
  const start = Math.max(0, Math.min(count, Math.floor(scrollTop / rowHeight)) - around);
  return { start, end: Math.min(count, start + Math.ceil(height / rowHeight) + 2 * around) };
}

/** The identifier or path being typed at `cursor`, for completion in a formula (R18). */
export function wordAt(text: string, cursor: number): { readonly start: number; readonly word: string } | null {
  const word = /[A-Za-z][A-Za-z0-9_]*(?:\.[A-Za-z0-9_]*)*$/.exec(text.slice(0, cursor))?.[0];
  if (word === undefined) return null;
  const start = cursor - word.length;
  // Inside a string literal nothing completes.
  const before = text.slice(0, start).replaceAll(/\\./g, '');
  const open = /^(?:[^"']|"[^"]*"|'[^']*')*$/.test(before);
  return open && !/[\w.]/.test(text[start - 1] ?? '') ? { start, word } : null;
}
