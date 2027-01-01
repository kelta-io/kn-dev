// What the checker said, where the builder shows it, and the ways out it offers (kn-dev spec p11/04
// R19). A way out is a list of edits on the definition that was sent, so a new one needs no code here.
import type { Shelf } from './model.ts';
import type { Block, Fix, Problem, Report } from './types.ts';

/** What of the builder a pointer into the definition means. */
export type Spot =
  | { readonly kind: 'chip'; readonly dataset: string; readonly shelf: Shelf; readonly index: number }
  | { readonly kind: 'filter'; readonly dataset: string }
  | { readonly kind: 'dataset'; readonly dataset: string }
  | { readonly kind: 'parameter'; readonly parameter: string }
  | { readonly kind: 'block'; readonly block: string }
  | { readonly kind: 'report' };

const SHELF: ReadonlySet<string> = new Set(['values', 'rows', 'columns', 'fields']);

const partsOf = (pointer: string): readonly string[] =>
  pointer
    .split('/')
    .slice(1)
    .map((part) => part.replaceAll('~1', '/').replaceAll('~0', '~'));

export function spotOf(report: Report, pointer: string): Spot {
  const [first, at, member, place] = partsOf(pointer);
  if (first === 'datasets') {
    const dataset = report.datasets[Number(at)]?.key;
    if (dataset === undefined) return { kind: 'report' };
    if (member !== undefined && SHELF.has(member) && place !== undefined) {
      return { kind: 'chip', dataset, shelf: member as Shelf, index: Number(place) };
    }
    return member === 'filter' ? { kind: 'filter', dataset } : { kind: 'dataset', dataset };
  }
  if (first === 'parameters') {
    const parameter = report.parameters?.[Number(at)]?.key;
    return parameter === undefined ? { kind: 'report' } : { kind: 'parameter', parameter };
  }
  const block = first === 'layout' ? blockAt(report, partsOf(pointer)) : undefined;
  return block === undefined ? { kind: 'report' } : { kind: 'block', block };
}

/** The innermost block a pointer goes through. */
function blockAt(report: Report, parts: readonly string[]): string | undefined {
  let at: unknown = report;
  let found: string | undefined;
  for (const part of parts) {
    at = typeof at === 'object' && at !== null ? (at as Record<string, unknown>)[part] : undefined;
    const block = at as Partial<Block> | undefined;
    if (block?.kind === 'component' && typeof block.id === 'string') found = block.id;
  }
  return found;
}

export const isSame = (left: Spot, right: Spot): boolean => JSON.stringify(left) === JSON.stringify(right);

const WEIGHT: Readonly<Record<Problem['severity'], number>> = { error: 0, warning: 1, notice: 2 };

/** Errors first, each as the checker ordered them. */
export const ordered = (problems: readonly Problem[]): readonly Problem[] =>
  [...problems].sort((left, right) => WEIGHT[left.severity] - WEIGHT[right.severity]);

export const errorsOf = (problems: readonly Problem[]): readonly Problem[] =>
  problems.filter(({ severity }) => severity === 'error');

/** The worst problem said of `spot`. */
export const problemAt = (report: Report, problems: readonly Problem[], spot: Spot): Problem | undefined =>
  ordered(problems).find((problem) => isSame(spotOf(report, problem.pointer), spot));

/** `report` with a way out's edits done; `null` when one of them does not fit it any more. */
export function repaired(report: Report, fix: Fix): Report | null {
  let next: unknown = report;
  for (const edit of fix.edits) {
    const done = applied(next, partsOf(edit.path), edit);
    if (done === undefined) return null;
    next = done.value;
  }
  return next as Report;
}

type Done = { readonly value: unknown } | undefined;

/** One RFC 6902 `add` or `replace`, on a copy. */
function applied(at: unknown, [part, ...rest]: readonly string[], edit: Fix['edits'][number]): Done {
  if (part === undefined) return { value: edit.value };
  if (typeof at !== 'object' || at === null) return undefined;
  if (Array.isArray(at)) {
    const index = part === '-' ? at.length : Number(part);
    if (!Number.isInteger(index) || index < 0 || index > at.length) return undefined;
    const next = [...at];
    if (rest.length > 0) {
      const inner = index < at.length ? applied(at[index], rest, edit) : undefined;
      if (inner === undefined) return undefined;
      next[index] = inner.value;
    } else if (edit.op === 'add') next.splice(index, 0, edit.value);
    else if (index < at.length) next[index] = edit.value;
    else return undefined;
    return { value: next };
  }
  const has = Object.hasOwn(at, part);
  if (rest.length === 0) return edit.op === 'add' || has ? { value: { ...at, [part]: edit.value } } : undefined;
  const inner = has ? applied((at as Record<string, unknown>)[part], rest, edit) : undefined;
  return inner === undefined ? undefined : { value: { ...at, [part]: inner.value } };
}
