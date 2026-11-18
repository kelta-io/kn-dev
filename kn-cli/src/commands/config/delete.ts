/**
 * `kelta config <type> delete <key>…` (kn-dev spec p5/20 C15): each key is read first (a missing
 * one is `CONFIG_ITEM_NOT_FOUND` and nothing is planned), then one items request with a delete
 * entry per key: one plan, its cascades shown, one apply with `allowDestructive`.
 */
import type { Connection } from '../../auth/session.ts';
import type { Context, Result } from '../../command.ts';
import { itemOrFail } from './items.ts';
import { planThenApply, type WriteOptions } from './plan.ts';
import type { ConfigType } from './types.ts';

export interface DeleteInput extends Omit<WriteOptions, 'verb' | 'check' | 'allowDestructive'> {
  keys: readonly string[];
  environment: string | undefined;
}

export async function runDelete(
  ctx: Context,
  connection: Connection,
  type: ConfigType,
  input: DeleteInput,
): Promise<Result> {
  for (const key of input.keys) await itemOrFail(ctx, connection, type, key);
  return planThenApply(
    ctx,
    connection,
    {
      items: [],
      deletes: input.keys.map((key) => ({ type: type.name, key })),
      ...(input.environment === undefined ? {} : { environment: input.environment }),
    },
    { verb: 'delete', yes: input.yes, dryRun: input.dryRun, allowDestructive: true, showValues: input.showValues },
  );
}
