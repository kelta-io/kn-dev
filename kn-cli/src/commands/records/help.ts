/**
 * C14: `records create|update <collection> --help` adds the collection's writable fields when the
 * profile has a session. It never refreshes a session (an expired access token prints the hint) and
 * never fails: any read failure prints the static help and one line saying how to see the fields.
 */
import type { Connection } from '../../auth/session.ts';
import type { Context } from '../../command.ts';
import { resolveConnection } from '../../config/resolve.ts';
import { readDefinition } from './definition.ts';

const HINT = "Fields: sign in (kelta auth login) and run this again to list the collection's fields";

/** A connection that only uses a token it already holds: no refresh, before or after a `401`. */
async function heldConnection(ctx: Context): Promise<Connection | null> {
  let connection: Connection;
  try {
    connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
  } catch {
    return null;
  }
  if (connection.store === null || connection.profile === null) return connection;
  const record = await connection.store.read(connection.profile.id).catch(() => null);
  if (record === null) return null;
  let token: string;
  if (record.kind === 'pat') token = record.token;
  else {
    const expires = Date.parse(record.accessExpiresAt);
    if (Number.isNaN(expires) || expires <= ctx.rt.now()) return null;
    token = record.accessToken;
  }
  return { ...connection, token: async () => token, refreshAfterUnauthorized: async () => false };
}

export async function fieldsHelp(ctx: Context, collection: string): Promise<string> {
  const connection = await heldConnection(ctx);
  if (connection === null) return HINT;
  try {
    const definition = await readDefinition(ctx, connection, collection);
    const lines = definition.fields
      .filter((f) => !f.systemMaintained)
      .map((f) => {
        const parts = [f.type];
        if (f.required) parts.push('required');
        if (f.enum !== undefined) parts.push(`one of ${f.enum.map((v) => JSON.stringify(v)).join('|')}`);
        if (f.reference !== undefined) parts.push(`reference to ${f.reference.target}`);
        if (f.writeOnly === true || f.classification === 'secret') parts.push('secret: --set-stdin');
        return `  ${f.name.padEnd(24)}${parts.join(', ')}`;
      });
    return `Fields of ${definition.name} (--set <field>=<value>):\n${lines.join('\n')}`;
  } catch {
    return HINT;
  }
}
