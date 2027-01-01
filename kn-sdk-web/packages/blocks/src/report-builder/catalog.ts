// What there is to report on (kn-dev spec p11/04 R10): the source card as one flat list a person walks,
// with references that open into their target's fields, and the part of a long list that is drawn.
import { entriesOf, SHELVES } from './model.ts';
import { type Card, type CardField, type CardMetric, type Dataset, isBlend, isFunction, type Value } from './types.ts';

export type CatalogRow =
  | { readonly kind: 'heading'; readonly id: string; readonly heading: 'metrics' | 'fields' }
  | { readonly kind: 'metric'; readonly id: string; readonly metric: CardMetric; readonly used: boolean }
  | {
      readonly kind: 'field';
      readonly id: string;
      readonly field: CardField;
      readonly level: number;
      readonly used: boolean;
      /** A reference that opens; `null` for a field that does not. */
      readonly open: boolean | null;
    }
  | { readonly kind: 'loading'; readonly id: string; readonly level: number };

export interface CatalogState {
  readonly card: Card;
  /** The cards of opened targets, by collection; absent while one is read. */
  readonly cards: ReadonlyMap<string, Card>;
  /** The paths of the opened references. */
  readonly opened: ReadonlySet<string>;
  readonly search: string;
  /** `reports.max-path-depth`: how many references a path may follow. */
  readonly depth: number;
}

const DEPTH = 3;
/** The most references a path follows when the setting does not reach this client. */
export const depthOf = (setting: unknown): number => (typeof setting === 'number' && setting >= 0 ? setting : DEPTH);

/** The paths and metrics a data set names. */
export function usedBy(dataset: Dataset | undefined): {
  readonly paths: ReadonlySet<string>;
  readonly metrics: ReadonlySet<string>;
} {
  const paths = new Set<string>();
  const metrics = new Set<string>();
  if (dataset !== undefined && !isBlend(dataset)) {
    for (const shelf of [...SHELVES, 'fields'] as const) {
      for (const entry of entriesOf(dataset, shelf) as readonly Value[]) {
        if ('metric' in entry) metrics.add(entry.metric);
        else if (isFunction(entry) || !('calc' in entry)) {
          const { field } = entry as { field?: string };
          if (field !== undefined) paths.add(field);
        }
      }
    }
  }
  return { paths, metrics };
}

const normal = (text: string): string => text.toLocaleLowerCase();
const has = (wanted: string, ...texts: readonly (string | undefined)[]): boolean =>
  texts.some((text) => text !== undefined && normal(text).includes(wanted));

const depthIn = (path: string): number => path.split('.').length - 1;
const nameIn = (path: string): string => path.slice(path.lastIndexOf('.') + 1);

/** The fields right under `prefix`: the card's own, else the target's card's, with their whole path. */
function under(state: CatalogState, prefix: string, target: string): readonly CardField[] | null {
  const start = `${prefix}.`;
  const own = state.card.fields.filter(
    (field) => field.path.startsWith(start) && !field.path.slice(start.length).includes('.'),
  );
  if (own.length > 0) return own;
  const card = state.cards.get(target);
  return card === undefined
    ? null
    : card.fields
        .filter((field) => !field.path.includes('.'))
        .map((field) => ({ ...field, path: `${start}${field.path}` }));
}

/** The list as it stands. A search looks through everything the card names, whatever is open. */
export function rowsOf(state: CatalogState, dataset: Dataset | undefined): readonly CatalogRow[] {
  const used = usedBy(dataset);
  const wanted = normal(state.search.trim());
  const list = dataset !== undefined && dataset.kind === 'records';
  const metrics = list
    ? []
    : state.card.metrics.filter(
        (metric) => wanted === '' || has(wanted, metric.label, metric.description, ...(metric.synonyms ?? [])),
      );
  const rows: CatalogRow[] = [];
  if (metrics.length > 0) {
    rows.push({ kind: 'heading', id: 'heading:metrics', heading: 'metrics' });
    for (const metric of metrics) {
      rows.push({ kind: 'metric', id: `metric:${metric.name}`, metric, used: used.metrics.has(metric.name) });
    }
  }
  const fields: CatalogRow[] = [];
  const add = (field: CardField, level: number): void => {
    const opens = field.target !== undefined && depthIn(field.path) < state.depth;
    const open = opens ? wanted === '' && state.opened.has(field.path) : null;
    fields.push({ kind: 'field', id: `field:${field.path}`, field, level, used: used.paths.has(field.path), open });
    if (open !== true) return;
    const inner = under(state, field.path, field.target as string);
    if (inner === null) fields.push({ kind: 'loading', id: `loading:${field.path}`, level: level + 1 });
    else for (const one of inner) add(one, level + 1);
  };
  if (wanted === '') for (const field of state.card.fields.filter(({ path }) => !path.includes('.'))) add(field, 0);
  else
    for (const field of state.card.fields) if (has(wanted, field.label, field.help, nameIn(field.path))) add(field, 0);
  return fields.length === 0
    ? rows
    : [...rows, { kind: 'heading', id: 'heading:fields', heading: 'fields' }, ...fields];
}

/** The collections whose cards the opened references still need. */
export function missingCards(state: CatalogState): readonly string[] {
  const missing = new Set<string>();
  const look = (fields: readonly CardField[]): void => {
    for (const field of fields) {
      if (field.target === undefined || !state.opened.has(field.path)) continue;
      const inner = under(state, field.path, field.target);
      if (inner === null) missing.add(field.target);
      else look(inner);
    }
  };
  look(state.card.fields.filter(({ path }) => !path.includes('.')));
  return [...missing];
}

/** Every field the builder knows of: the card's and those of opened targets, by path. */
export function knownFields(state: CatalogState): readonly CardField[] {
  const extra: CardField[] = [];
  const look = (fields: readonly CardField[]): void => {
    for (const field of fields) {
      if (field.target === undefined || !state.opened.has(field.path)) continue;
      const inner = under(state, field.path, field.target) ?? [];
      extra.push(...inner.filter(({ path }) => !state.card.fields.some((one) => one.path === path)));
      look(inner);
    }
  };
  look(state.card.fields.filter(({ path }) => !path.includes('.')));
  return [...state.card.fields, ...extra];
}

/** More rows than this are windowed (R10). */
export const ALL_ROWS = 200;
/** Rows drawn above and below those in view. */
const OVERSCAN = 8;

export interface Window {
  readonly from: number;
  readonly to: number;
}

/** The rows of a list to draw, for where it is scrolled to. */
export function windowOf(count: number, top: number, height: number, row: number): Window {
  if (count <= ALL_ROWS) return { from: 0, to: count };
  const from = Math.max(0, Math.floor(top / row) - OVERSCAN);
  return { from, to: Math.min(count, Math.ceil((top + height) / row) + OVERSCAN) };
}
