/** The layout of `kn.interval-tree` (kn-dev spec p4/16 G6): rows nested by parent on one time axis. */
import { type RowPath, valueAt } from '../data-table/format.ts';

export interface IntervalPaths {
  readonly id: RowPath;
  readonly parent: RowPath;
  readonly start: RowPath;
  readonly duration: RowPath;
  readonly label: RowPath;
}

export interface IntervalRow {
  readonly id: string;
  readonly label: string;
  readonly depth: number;
  /** Milliseconds since the axis start. */
  readonly offset: number;
  readonly duration: number;
  /** Percentages of the axis: where the bar starts and how wide it is. */
  readonly left: number;
  readonly width: number;
}

export interface IntervalLayout {
  readonly rows: readonly IntervalRow[];
  /** The axis length in milliseconds. */
  readonly span: number;
}

/** A start as milliseconds: a number, or a date-time string. */
function instant(value: unknown): number | null {
  if (typeof value === 'number' && Number.isFinite(value)) {
    return value;
  }
  if (typeof value === 'string' && value !== '') {
    const time = new Date(value).getTime();
    return Number.isFinite(time) ? time : null;
  }
  return null;
}

function text(value: unknown): string | null {
  if (typeof value === 'string' && value !== '') {
    return value;
  }
  return typeof value === 'number' && Number.isFinite(value) ? String(value) : null;
}

/**
 * The rows in tree order: each root by start, then its children by start, depth first. A row
 * without an id or a start is left out; a row whose parent is absent, or that would close a cycle,
 * is a root. A missing or negative duration is zero.
 */
export function layout(source: readonly unknown[], paths: IntervalPaths): IntervalLayout {
  interface Item {
    readonly id: string;
    readonly parent: string | null;
    readonly start: number;
    readonly duration: number;
    readonly label: string;
  }
  const items = new Map<string, Item>();
  for (const row of source) {
    const id = text(valueAt(row, paths.id));
    const start = instant(valueAt(row, paths.start));
    if (id === null || start === null || items.has(id)) {
      continue;
    }
    const raw = valueAt(row, paths.duration);
    const duration = typeof raw === 'number' && Number.isFinite(raw) && raw > 0 ? raw : 0;
    items.set(id, {
      id,
      parent: text(valueAt(row, paths.parent)),
      start,
      duration,
      label: text(valueAt(row, paths.label)) ?? id,
    });
  }
  if (items.size === 0) {
    return { rows: [], span: 0 };
  }
  // A parent chain that comes back to the row is broken at the row: it becomes a root.
  const parentOf = (item: Item): string | null => {
    if (item.parent === null || !items.has(item.parent)) {
      return null;
    }
    const seen = new Set([item.id]);
    for (let at: string | null = item.parent; at !== null; at = items.get(at)?.parent ?? null) {
      if (seen.has(at)) {
        return null;
      }
      seen.add(at);
      if (!items.has(at)) {
        break;
      }
    }
    return item.parent;
  };
  const children = new Map<string | null, Item[]>();
  for (const item of items.values()) {
    const parent = parentOf(item);
    children.set(parent, [...(children.get(parent) ?? []), item]);
  }
  const byStart = (a: Item, b: Item) => a.start - b.start || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
  const first = Math.min(...[...items.values()].map((item) => item.start));
  const last = Math.max(...[...items.values()].map((item) => item.start + item.duration));
  const span = last - first;
  const rows: IntervalRow[] = [];
  const visit = (parent: string | null, depth: number): void => {
    for (const item of [...(children.get(parent) ?? [])].sort(byStart)) {
      const offset = item.start - first;
      rows.push({
        id: item.id,
        label: item.label,
        depth,
        offset,
        duration: item.duration,
        left: span === 0 ? 0 : (offset / span) * 100,
        width: span === 0 ? 100 : (item.duration / span) * 100,
      });
      visit(item.id, depth + 1);
    }
  };
  visit(null, 0);
  return { rows, span };
}

/** Five ticks from zero to the span, in milliseconds. */
export function ticks(span: number): readonly number[] {
  return [0, 0.25, 0.5, 0.75, 1].map((part) => span * part);
}
