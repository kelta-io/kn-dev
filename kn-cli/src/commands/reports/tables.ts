/**
 * A run's result as text (kn-dev spec p11/07 R21; kn-protocol `report-result.v1`): a table per data
 * set, its figures as the server wrote them, and on stderr what each says about itself. Cells are
 * separated by tabs, as in every list.
 */
import { cell } from '../shared/lists.ts';

interface ResultColumn {
  label: string;
  bucket?: unknown;
}

interface KeyValue {
  value?: unknown;
  label?: string;
  state?: string;
}

interface Member {
  kind: 'group' | 'subtotal' | 'other' | 'total';
  keys: KeyValue[];
}

type Cell = { value: unknown; previous?: unknown } | null;

interface Shown {
  key: string;
  title?: string;
  status: 'ok';
  hidden: { rows: number; columns: number; values: number };
  notes: string[];
}

export interface GroupTable extends Shown {
  kind: 'groups' | 'blend';
  rowKeys: ResultColumn[];
  columnKeys: ResultColumn[];
  values: ResultColumn[];
  rows: Member[];
  columns: Member[];
  /** `cells[row][column][value]`. */
  cells: Cell[][][];
  totalsCoverAll?: boolean;
}

export interface RecordTable extends Shown {
  kind: 'records';
  fields: ResultColumn[];
  rows: Array<{ id: string; cells: KeyValue[] }>;
  more: boolean;
}

export interface Stopped {
  key: string;
  title?: string;
  kind: string;
  status: 'refused' | 'noAccess' | 'tooLarge' | 'timedOut';
  hint?: string;
  meta?: { limit?: number };
}

export type Dataset = GroupTable | RecordTable | Stopped;

const WORDS: Record<Exclude<Member['kind'], 'group'>, string> = {
  subtotal: 'Subtotal',
  other: 'Other',
  total: 'Total',
};

const NOTES: Record<string, string> = {
  RELATED_RECORDS_NOT_ALL_READABLE: 'a filter reads related records, and you can open only some of them',
  COMPARISON_LEFT_OUT: 'there is nothing to compare with, so the comparison is left out',
  CURRENCIES_MIXED: 'amounts in more than one currency are not added up',
};

/** A figure or a value: an amount with its currency, a list with commas, anything else as sent. */
function datum(value: unknown): string {
  if (Array.isArray(value)) return cell(value.join(', '));
  if (typeof value === 'object' && value !== null) {
    const { amount, currency } = value as { amount?: unknown; currency?: unknown };
    return cell(`${String(amount)} ${String(currency)}`);
  }
  return cell(value);
}

/** A period by its unit: a key without a label is the period's first moment. */
function period(start: string, unit: unknown): string {
  const [year = '', month = ''] = start.split('-');
  switch (unit) {
    case 'year':
      return year;
    case 'quarter':
      return `${year}-Q${Math.ceil(Number(month) / 3)}`;
    case 'month':
      return `${year}-${month}`;
    case 'week':
    case 'day':
      return start.slice(0, 10);
    default:
      return start;
  }
}

function keyText(column: ResultColumn | undefined, key: KeyValue): string {
  if (key.state === 'noAccess') return 'no access';
  if (key.label !== undefined) return cell(key.label);
  return typeof key.value === 'string' ? cell(period(key.value, column?.bucket)) : datum(key.value);
}

/** A member's keys as cells; what stands for several groups says so in the first cell it has free. */
function memberCells(member: Member, columns: readonly ResultColumn[]): string[] {
  const cells = member.keys.map((key, i) => keyText(columns[i], key));
  if (member.kind !== 'group') cells.push(WORDS[member.kind]);
  return cells;
}

function groups(table: GroupTable): string[][] {
  // The value's columns, and beside one that was compared, the figures before.
  const figures = table.values.flatMap((value, v) => {
    const compared = table.cells.some((row) => row.some((column) => column[v]?.previous !== undefined));
    const now = { label: value.label, of: (c: Cell | undefined) => c?.value };
    return compared
      ? [
          { v, ...now },
          { v, label: `${value.label} (before)`, of: (c: Cell | undefined) => c?.previous },
        ]
      : [{ v, ...now }];
  });
  const across = table.columns.map((member) => memberCells(member, table.columnKeys).join(' / '));
  const label = (column: number, figure: string): string => {
    if (table.columnKeys.length === 0) return figure;
    return figures.length === 1 ? (across[column] as string) : `${across[column]} / ${figure}`;
  };
  const header = [
    ...table.rowKeys.map((key) => cell(key.label)),
    ...table.columns.flatMap((_, c) => figures.map((figure) => cell(label(c, figure.label)))),
  ];
  const rows = table.rows.map((member, r) => {
    const keys = table.rowKeys.length === 0 ? [] : memberCells(member, table.rowKeys);
    while (keys.length < table.rowKeys.length) keys.push('');
    return [...keys, ...table.columns.flatMap((_, c) => figures.map((f) => datum(f.of(table.cells[r]?.[c]?.[f.v]))))];
  });
  return [header, ...rows];
}

function recordRows(table: RecordTable): string[][] {
  return [
    table.fields.map((field) => cell(field.label)),
    ...table.rows.map((row) => row.cells.map((key, i) => keyText(table.fields[i], key))),
  ];
}

export function titleOf(dataset: Dataset): string {
  return cell(dataset.title ?? dataset.key);
}

/** The tables of the data sets that ran, each under its title when there are several. */
export function tables(datasets: readonly Dataset[]): string | null {
  const shown = datasets.filter((dataset): dataset is GroupTable | RecordTable => dataset.status === 'ok');
  if (shown.length === 0) return null;
  return shown
    .map((dataset) => {
      const lines = dataset.kind === 'records' ? recordRows(dataset) : groups(dataset);
      const text = dataset.rows.length === 0 ? 'no rows' : lines.map((line) => line.join('\t')).join('\n');
      return shown.length === 1 ? text : `${titleOf(dataset)}\n${text}`;
    })
    .join('\n\n');
}

function stopped(dataset: Stopped): string {
  const hint = dataset.hint === undefined ? '' : ` ${cell(dataset.hint)}`;
  switch (dataset.status) {
    case 'refused':
      return `it needs a field you cannot read.${hint}`;
    case 'noAccess':
      return `you have no access to its records.${hint}`;
    case 'tooLarge': {
      const limit = dataset.meta?.limit;
      return `it has more groups than the ${limit === undefined ? 'limit' : `${limit} it may have`}.${hint}`;
    }
    case 'timedOut':
      return `it took too long.${hint}`;
    default:
      return `it did not run (${cell(dataset.status)}).${hint}`;
  }
}

/** What the data sets say about themselves, a line each: why one did not run, what one leaves out. */
export function remarks(datasets: readonly Dataset[]): string[] {
  const lines: string[] = [];
  for (const dataset of datasets) {
    const title = titleOf(dataset);
    if (dataset.status !== 'ok') {
      lines.push(`warning: ${title} is not shown: ${stopped(dataset)}`);
      continue;
    }
    const hidden = dataset.hidden.rows + dataset.hidden.columns + dataset.hidden.values;
    if (hidden > 0) lines.push(`note: ${title}: fields you cannot read are left out (${hidden})`);
    for (const note of dataset.notes) lines.push(`note: ${title}: ${NOTES[note] ?? cell(note)}`);
    if (dataset.kind === 'records' && dataset.more) lines.push(`note: ${title}: there are more records than shown`);
    if (dataset.kind !== 'records' && dataset.totalsCoverAll === true) {
      lines.push(`note: ${title}: some groups are not shown, and the totals count them too`);
    }
  }
  return lines;
}
