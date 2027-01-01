/**
 * `--param <key>=<value>` as a run takes it (kn-dev spec p11/07 R21), typed by the report's own
 * parameters. `null` is no value, as for a record's field. A `multiple` parameter's option repeats.
 * What a value may be beyond its form (a choice's options, a preset's name) is the server's to say.
 */
import { CliError } from '../../errors.ts';
import type { Parameter, Report } from './resolve.ts';

const NUMBER = /^-?(0|[1-9]\d*)(\.\d+)?([eE][+-]?\d+)?$/;
const DATE = /^\d{4}-\d{2}-\d{2}$/;
const INSTANT = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d{1,9})?(Z|[+-]\d{2}:\d{2})$/i;
const PRESET = /^[a-z0-9][a-z0-9-]*$/;

function invalid(parameter: Parameter, raw: string, what: string): CliError {
  return new CliError('INVALID_VALUE', `--param ${parameter.key} is ${parameter.type}: '${raw}' is not ${what}`);
}

function real(raw: string, form: RegExp): boolean {
  return form.test(raw) && !Number.isNaN(Date.parse(raw));
}

function dateRange(parameter: Parameter, raw: string): unknown {
  const ends = raw.split('..');
  const [from = '', to = ''] = ends;
  if (ends.length === 1 && PRESET.test(raw) && !DATE.test(raw)) return { preset: raw };
  if (ends.length !== 2 || ![from, to].every((end) => real(end, DATE) || real(end, INSTANT))) {
    throw invalid(
      parameter,
      raw,
      'a preset like last-month, or <from>..<to> like 2026-01-01..2026-02-01 (the end is not in it)',
    );
  }
  return { from, to };
}

function one(parameter: Parameter, raw: string): unknown {
  switch (parameter.type) {
    case 'dateRange':
      return dateRange(parameter, raw);
    case 'date':
      if (!real(raw, DATE)) throw invalid(parameter, raw, 'a date like 2026-01-31');
      return raw;
    case 'number':
      // Sent as text, as a result has it: a JSON number would lose digits.
      if (!NUMBER.test(raw)) throw invalid(parameter, raw, 'a number');
      return raw;
    case 'boolean':
      if (raw !== 'true' && raw !== 'false') throw invalid(parameter, raw, 'true or false');
      return raw === 'true';
    default:
      return raw;
  }
}

/** The run's `parameters`; an unknown key, or none for a required one, is a usage error. */
export function parametersOf(report: Report, given: ReadonlyArray<[string, string]>): Record<string, unknown> {
  const values = new Map<string, string[]>();
  for (const [key, raw] of given) values.set(key, [...(values.get(key) ?? []), raw]);
  const out: Record<string, unknown> = {};
  for (const [key, raws] of values) {
    const parameter = report.parameters.find((p) => p.key === key);
    if (parameter === undefined) {
      const known = report.parameters.map((p) => p.key).join(', ');
      throw new CliError(
        'INVALID_ARGUMENTS',
        `the report has no parameter '${key}'; it has ${known === '' ? 'none' : known}`,
      );
    }
    const [first = ''] = raws;
    if (raws.length > 1 && !parameter.multiple) {
      throw new CliError('INVALID_ARGUMENTS', `--param ${key} takes one value`);
    }
    if (raws.length === 1 && first === 'null') out[key] = null;
    else if (parameter.multiple) out[key] = raws.map((raw) => one(parameter, raw));
    else out[key] = one(parameter, first);
  }
  const needed = report.parameters
    .filter((p) => p.required && ((p.key in out ? out[p.key] : p.default) ?? null) === null)
    .map((p) => `--param ${p.key}=<${p.type}>`);
  if (needed.length > 0) throw new CliError('INVALID_ARGUMENTS', `the report needs ${needed.join(', ')}`);
  return out;
}
