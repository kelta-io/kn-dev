/**
 * `kelta config <type> list` (kn-dev spec p5/20 C18): every item of the type; `--provenance` and
 * `--in-tree` are the server's filters, `--prefix` keeps the keys that start with it.
 */
import type { Connection } from '../../auth/session.ts';
import type { Context, Result } from '../../command.ts';
import { CliError } from '../../errors.ts';
import { listItems } from './items.ts';
import type { ConfigType } from './types.ts';

export interface ListOptions {
  provenance?: string;
  inTree?: string;
  prefix?: string;
}

export async function runList(
  ctx: Context,
  connection: Connection,
  type: ConfigType,
  options: ListOptions,
): Promise<Result> {
  const filters: Record<string, string> = {};
  if (options.provenance !== undefined) filters.provenance = options.provenance;
  if (options.inTree !== undefined) {
    if (options.inTree !== 'true' && options.inTree !== 'false') {
      throw new CliError('INVALID_ARGUMENTS', '--in-tree is true or false');
    }
    filters.inTree = options.inTree;
  }
  const prefix = options.prefix ?? '';
  const items = (await listItems(ctx, connection, type, filters)).filter((item) => item.key.startsWith(prefix));
  const data = items.map(({ key, provenance, modified, personal, inTree, content }) => ({
    key,
    provenance,
    modified,
    personal,
    inTree,
    content,
  }));
  const label = (content: Record<string, unknown>): string => {
    const value = type.displayField === null ? undefined : content[type.displayField];
    return value === undefined || value === null ? '-' : typeof value === 'string' ? value : JSON.stringify(value);
  };
  const text =
    items.length === 0
      ? `No ${type.name} items.`
      : items
          .map((i) => `${i.key}\t${i.provenance ?? '-'}\t${i.modified ? 'modified' : '-'}\t${label(i.content)}`)
          .join('\n');
  return { data, text };
}
