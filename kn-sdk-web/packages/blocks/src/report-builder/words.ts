// The server's words for what a definition says (kn-dev spec p11/04 R12), found again in the definition
// as it stands: a pointer holds for the definition that was checked, and a key outlives a move.

import { filterOf, partsOf, sendable } from './filters.ts';
import { entriesOf, type Shelf } from './model.ts';
import type { Checked, Dataset, FilterPart, Report } from './types.ts';

export interface Words {
  /** An entry's words, by its key. */
  readonly entries: ReadonlyMap<string, string>;
  /** A filter part's words, by what it says. */
  readonly parts: ReadonlyMap<string, string>;
}

const NONE: Words = { entries: new Map(), parts: new Map() };
const SAYS: ReadonlySet<string> = new Set(['measure', 'split']);
const SHELVES: readonly Shelf[] = ['values', 'rows', 'columns', 'fields'];

/** `of` is the definition `checked` is about. */
export function wordsIn(of: Report | null, checked: Checked | null, key: string): Words {
  const at = of?.datasets.findIndex((dataset) => dataset.key === key) ?? -1;
  const dataset = of?.datasets[at];
  const reading = checked?.reading?.find((one) => one.key === key);
  if (dataset === undefined || reading === undefined) return NONE;
  const said = new Map<string, string>();
  for (const { kind, pointer, text } of reading.rows) {
    const own = pointer === undefined || said.has(pointer) || (!SAYS.has(kind) && !pointer.includes('/filter/'));
    if (!own) said.set(pointer, text);
  }
  const entries = new Map<string, string>();
  for (const shelf of SHELVES) {
    for (const [index, entry] of entriesOf(dataset, shelf).entries()) {
      const text = said.get(`/datasets/${at}/${shelf}/${index}`);
      if (text !== undefined) entries.set(entry.key, text);
    }
  }
  const filter = filterOf(dataset);
  const parts = new Map<string, string>();
  for (const [index, part] of partsOf(filter).entries()) {
    const mode = filter !== undefined && 'any' in filter ? 'any' : 'all';
    const text = said.get(`/datasets/${at}/filter/${mode}/${index}`);
    if (text !== undefined) parts.set(JSON.stringify(part), text);
  }
  return { entries, parts };
}

/** A filter part as it is sent: one still being written says nothing yet. */
export function partWords(words: Words, dataset: Dataset, part: FilterPart): string | undefined {
  const alone = { ...dataset, filter: { all: [part] } } as unknown as Dataset;
  const sent = sendable({ schemaVersion: 1, datasets: [alone] } as Report).datasets[0];
  const [kept] = partsOf(filterOf(sent));
  return kept === undefined ? undefined : words.parts.get(JSON.stringify(kept));
}

export interface Line {
  readonly dataset: string;
  readonly text: string;
}

/** What two readings do not share (R9): a data set's name tells equal lines of two sets apart. */
export function differing(
  now: Checked['reading'],
  then: Checked['reading'],
): { readonly only: readonly Line[]; readonly gone: readonly Line[] } {
  const lines = (reading: Checked['reading']): readonly Line[] =>
    (reading ?? []).flatMap(({ title, rows }) => rows.map(({ text }) => ({ dataset: title, text })));
  const without = (some: readonly Line[], others: readonly Line[]): readonly Line[] => {
    const known = new Set(others.map((line) => JSON.stringify(line)));
    return some.filter((line) => !known.has(JSON.stringify(line)));
  };
  const [left, right] = [lines(now), lines(then)];
  return { only: without(right, left), gone: without(left, right) };
}
