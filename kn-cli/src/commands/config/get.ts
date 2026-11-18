/**
 * `kelta config <type> get <key>` and `schema` (kn-dev spec p5/20 C19): the item form or the
 * type's schema alone, in the canonical pretty form, in text and json alike.
 */
import type { Connection } from '../../auth/session.ts';
import { type Context, PRINTED, type Result } from '../../command.ts';
import { canonicalPretty } from './canonical.ts';
import { itemOrFail } from './items.ts';
import { type ConfigType, readSchema } from './types.ts';

export async function runGet(ctx: Context, connection: Connection, type: ConfigType, key: string): Promise<Result> {
  const item = await itemOrFail(ctx, connection, type, key);
  ctx.rt.io.out(canonicalPretty(item.content));
  return PRINTED;
}

export async function runSchema(ctx: Context, connection: Connection, type: ConfigType): Promise<Result> {
  ctx.rt.io.out(canonicalPretty(await readSchema(ctx, connection, type)));
  return PRINTED;
}
