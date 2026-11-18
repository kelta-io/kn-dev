/**
 * Filters and sort (kn-dev spec p5/21 C10): `--filter <field>[.<op>]=<value>` becomes
 * `filter[<field>][<op>]=<value>`. The field is `id` or a field of the definition; field names hold
 * no `.`, so the last `.` before `=` starts the operator. The operator and value go as given: the
 * grammar is the server's (`400` `INVALID_QUERY`).
 */
import { CliError } from '../../errors.ts';
import { type Definition, unknownField } from './definition.ts';

export interface Filter {
  field: string;
  op: string | null;
  value: string;
}

export function parseFilter(raw: string): Filter {
  const at = raw.indexOf('=');
  if (at === -1) throw new CliError('INVALID_ARGUMENTS', `--filter is <field>[.<op>]=<value>: '${raw}' has no =`);
  const left = raw.slice(0, at);
  const value = raw.slice(at + 1);
  const dot = left.lastIndexOf('.');
  const field = dot === -1 ? left : left.slice(0, dot);
  const op = dot === -1 ? null : left.slice(dot + 1);
  if (field === '' || op === '') {
    throw new CliError('INVALID_ARGUMENTS', `--filter is <field>[.<op>]=<value>: '${raw}' has an empty part`);
  }
  return { field, op, value };
}

export function applyFilters(definition: Definition, filters: readonly Filter[], query: URLSearchParams): void {
  const names = ['id', ...definition.fields.map((f) => f.name)];
  for (const filter of filters) {
    if (!names.includes(filter.field)) throw unknownField(filter.field, names, `--filter: ${definition.name}`);
    const key = filter.op === null ? `filter[${filter.field}]` : `filter[${filter.field}][${filter.op}]`;
    query.append(key, filter.value);
  }
}
