/** Arguments every command reads the same way: JSON from `--data`, RFC 3339 instants, integers. */
import { readFileSync } from 'node:fs';
import { CliError } from '../../errors.ts';
import type { Runtime } from '../../runtime.ts';

/** `raw` as JSON: the text itself, `@file`, or `-` for standard input. */
export async function readJson(rt: Pick<Runtime, 'io'>, raw: string, flag: string): Promise<unknown> {
  let text: string;
  if (raw === '-') text = await rt.io.readStdin();
  else if (raw.startsWith('@')) {
    try {
      text = readFileSync(raw.slice(1), 'utf-8');
    } catch (error) {
      throw new CliError(
        'INVALID_ARGUMENTS',
        `${flag} ${raw}: ${error instanceof Error ? error.message : String(error)}`,
      );
    }
  } else text = raw;
  try {
    return JSON.parse(text);
  } catch {
    throw new CliError('INVALID_ARGUMENTS', `${flag} is not JSON`);
  }
}

/** `raw` as a JSON object. */
export async function readObject(rt: Pick<Runtime, 'io'>, raw: string, flag: string): Promise<Record<string, unknown>> {
  const value = await readJson(rt, raw, flag);
  if (typeof value !== 'object' || value === null || Array.isArray(value)) {
    throw new CliError('INVALID_ARGUMENTS', `${flag} is a JSON object`);
  }
  return value as Record<string, unknown>;
}

const RFC3339 = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d{1,9})?(Z|[+-]\d{2}:\d{2})$/i;

/** C32: an RFC 3339 instant, else `INVALID_ARGUMENTS`. */
export function instant(raw: string, flag: string): string {
  if (!RFC3339.test(raw) || Number.isNaN(Date.parse(raw))) {
    throw new CliError('INVALID_ARGUMENTS', `${flag} is an RFC 3339 instant, as 2026-11-01T00:00:00Z`);
  }
  return raw;
}

/** `--name=value` splits at the first `=`; an empty name is refused. */
export function assignment(raw: string, flag: string): [string, string] {
  const at = raw.indexOf('=');
  if (at <= 0) throw new CliError('INVALID_ARGUMENTS', `${flag} is <name>=<value>: '${raw}'`);
  return [raw.slice(0, at), raw.slice(at + 1)];
}

export function listOption(options: Readonly<Record<string, unknown>>, name: string): string[] {
  const value = options[name];
  return Array.isArray(value) ? value.filter((v): v is string => typeof v === 'string') : [];
}
