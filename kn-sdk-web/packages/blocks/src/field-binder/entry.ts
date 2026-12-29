/** What a prop that takes a field stores: kn-protocol `schemas/ui/field-value.v1` (kn-dev spec p8/40 R16). */
import type { ValueFormat } from '../format/value.ts';

export interface PathEntry {
  readonly path: string;
  readonly label?: string | undefined;
  readonly format?: ValueFormat | undefined;
}

export interface FormulaEntry {
  readonly formula: string;
  readonly label: string;
  readonly format?: ValueFormat | undefined;
}

export type FieldEntry = string | PathEntry | FormulaEntry;

const isObject = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

export const isFormulaEntry = (value: unknown): value is FormulaEntry =>
  isObject(value) && typeof value.formula === 'string';

/** The field or path an entry names; null for a calculated value and anything else. */
export function pathOfEntry(value: unknown): string | null {
  if (typeof value === 'string') return value === '' ? null : value;
  return isObject(value) && typeof value.path === 'string' ? value.path : null;
}

/** An entry as stored: a string when only a path is set (R16). */
export function storedEntry(entry: PathEntry | FormulaEntry): FieldEntry {
  const label = entry.label?.trim() ?? '';
  const format = entry.format === undefined ? {} : { format: entry.format };
  if ('formula' in entry) return { formula: entry.formula, label, ...format };
  return label === '' && entry.format === undefined
    ? entry.path
    : { path: entry.path, ...(label === '' ? {} : { label }), ...format };
}

/** An entry nothing here understands, as raw text (R8). */
export const rawText = (value: unknown): string => (typeof value === 'string' ? value : JSON.stringify(value));
