// The values a schedule builds its report with (kn-dev spec p11/06 R4): from the address the report
// page writes (`p.<key>`), as the server takes them.
import type { PageParameter } from './types.ts';

export interface Range {
  readonly preset?: string;
  readonly from?: string;
  readonly to?: string;
}

const DAY = /^\d{4}-\d{2}-\d{2}$/;

/** What the text `p.<key>` names, or `undefined` when it is none of this parameter's values. */
export function addressed(parameter: PageParameter, text: string): unknown {
  if (text === '') return parameter.required ? undefined : null;
  if (parameter.type === 'dateRange') {
    const [from = '', to] = text.split('..');
    if (to === undefined) return { preset: text };
    return DAY.test(from) && DAY.test(to) && from < to ? { from, to } : undefined;
  }
  const one = (item: string): unknown => {
    switch (parameter.type) {
      case 'number':
        return /^-?\d+(\.\d+)?$/.test(item) ? item : undefined;
      case 'date':
        return DAY.test(item) ? item : undefined;
      case 'boolean':
        return item === 'true' ? true : item === 'false' ? false : undefined;
      case 'choice':
        return parameter.options?.some(({ value }) => value === item) === true ? item : undefined;
      default:
        return item;
    }
  };
  if (!parameter.multiple) return one(text);
  const items = text.split(',').map((item) => one(item.replaceAll('%2C', ',').replaceAll('%25', '%')));
  return items.includes(undefined) ? undefined : items;
}

/** The values of a report's address as they came, for the way back to it. */
export function carried(
  parameters: readonly PageParameter[],
  query: (name: string) => string | null,
): Record<string, string> {
  const values: Record<string, string> = {};
  for (const { key } of parameters) {
    const text = query(`p.${key}`);
    if (text !== null) values[`p.${key}`] = text;
  }
  return values;
}

/** The values a page's address chose; the report's defaults hold for the rest. */
export function chosen(
  parameters: readonly PageParameter[],
  query: (name: string) => string | null,
): Record<string, unknown> {
  const values: Record<string, unknown> = {};
  for (const parameter of parameters) {
    const text = query(`p.${parameter.key}`);
    const value = text === null ? undefined : addressed(parameter, text);
    if (value !== undefined) values[parameter.key] = value;
  }
  return values;
}
