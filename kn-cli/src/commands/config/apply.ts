/**
 * `kelta config <type> apply [key] [-f <file>…]` (kn-dev spec p5/20 C13, C14): one items request
 * for every item given, one plan, one atomic apply. The base item is the `-f` item, else (with
 * `key`) the live item, else `{}`; generated flags and `--unset` edit it.
 *
 * A flag edit of the live item may change only the pointers it names: a plan that changes another
 * pointer of that item (someone changed it after the read) is `ITEM_CHANGED`. With `key`, a plan
 * that writes another key is `KEY_MISMATCH`: a rename is an apply of the new item, then a delete.
 */
import { readFileSync, statSync } from 'node:fs';

import type { Connection } from '../../auth/session.ts';
import type { Context, Result } from '../../command.ts';
import { CliError } from '../../errors.ts';
import { applyEdits, type Edits, editedPointers, hasEdits } from './flags.ts';
import { itemOrFail } from './items.ts';
import type { Plan } from './output.ts';
import { planThenApply, type WriteOptions } from './plan.ts';
import type { ConfigType } from './types.ts';

/** C13: a file holds at most this many bytes. */
export const MAX_FILE_BYTES = 32 * 1024 * 1024;

export interface ApplyInput extends Omit<WriteOptions, 'verb' | 'check'> {
  key: string | undefined;
  files: readonly string[];
  edits: Edits;
  environment: string | undefined;
}

function refuse(detail: string): CliError {
  return new CliError('INVALID_ARGUMENTS', detail);
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** One file's item forms: a JSON object, or an array of them. */
export function itemsOfText(text: string, name: string): Record<string, unknown>[] {
  if (Buffer.byteLength(text, 'utf-8') > MAX_FILE_BYTES) throw refuse(`${name} is over 32 MiB`);
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    throw refuse(`${name} is not JSON`);
  }
  const items = Array.isArray(value) ? value : [value];
  if (!items.every(isObject)) throw refuse(`${name} holds an item form that is not a JSON object`);
  return items;
}

export async function readItemFiles(ctx: Context, files: readonly string[]): Promise<Record<string, unknown>[]> {
  if (files.filter((file) => file === '-').length > 1) throw refuse('standard input (-f -) is read once');
  const items: Record<string, unknown>[] = [];
  for (const file of files) {
    let text: string;
    if (file === '-') text = await ctx.rt.io.readStdin();
    else {
      try {
        if (statSync(file).size > MAX_FILE_BYTES) throw refuse(`${file} is over 32 MiB`);
        text = readFileSync(file, 'utf-8');
      } catch (error) {
        if (error instanceof CliError) throw error;
        throw refuse(`-f ${file}: ${error instanceof Error ? error.message : String(error)}`);
      }
    }
    items.push(...itemsOfText(text, file === '-' ? 'standard input' : file));
  }
  return items;
}

/** Whether `pointer` is one of `allowed` or under one. */
function within(pointer: string, allowed: readonly string[]): boolean {
  return allowed.some((a) => pointer === a || pointer.startsWith(`${a}/`));
}

/** C14's checks of the plan of a keyed apply. */
export function keyedCheck(type: ConfigType, key: string, allowed: readonly string[] | null): (plan: Plan) => void {
  return (plan) => {
    const other = plan.steps.find((step) => step.type !== type.name || step.key !== key);
    if (other !== undefined) {
      throw new CliError(
        'KEY_MISMATCH',
        `the plan writes ${other.type} '${other.key}', not '${key}': a rename is an apply of the new item, then a delete of the old`,
      );
    }
    if (allowed === null) return;
    for (const step of plan.steps) {
      const changed = (step.changes ?? []).find((change) => !within(change.pointer, allowed));
      if (changed !== undefined) {
        throw new CliError(
          'ITEM_CHANGED',
          `${type.name} '${key}' changed at ${changed.pointer} since it was read; nothing was applied. Run it again`,
        );
      }
    }
  };
}

export async function runApply(
  ctx: Context,
  connection: Connection,
  type: ConfigType,
  input: ApplyInput,
): Promise<Result> {
  const fromFiles = await readItemFiles(ctx, input.files);
  const edited = hasEdits(input.edits);
  if (edited && fromFiles.length > 1) throw refuse('flags and --unset edit one item; the files hold several');
  let items: Record<string, unknown>[];
  let liveBase = false;
  if (fromFiles.length > 0) items = fromFiles;
  else if (input.key !== undefined) {
    items = [(await itemOrFail(ctx, connection, type, input.key)).content];
    liveBase = true;
  } else if (edited) items = [{}];
  else throw refuse('nothing to apply: pass -f <file>, a key with flags, or flags for a new item');
  if (edited) items = [applyEdits(items[0] as Record<string, unknown>, input.edits)];
  const check =
    input.key === undefined ? undefined : keyedCheck(type, input.key, liveBase ? editedPointers(input.edits) : null);
  return planThenApply(
    ctx,
    connection,
    {
      items: items.map((content) => ({ configType: type.name, content })),
      deletes: [],
      ...(input.environment === undefined ? {} : { environment: input.environment }),
    },
    {
      verb: 'apply',
      yes: input.yes,
      dryRun: input.dryRun,
      allowDestructive: input.allowDestructive,
      showValues: input.showValues,
      ...(check === undefined ? {} : { check }),
    },
  );
}
