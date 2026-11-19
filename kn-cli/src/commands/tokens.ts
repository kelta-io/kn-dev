/**
 * `kelta tokens list|create|revoke` (kn-dev spec p5/21 C26–C28): the caller's own personal access
 * tokens (`/api/me/tokens`), or with `--user` a user's (`/api/admin/users/{id}/tokens`). A minted
 * token is printed once, on stdout only: never in `--verbose`, a log, the config, an error or the
 * store, and `create` does not sign the profile in with it.
 */

import type { Connection } from '../auth/session.ts';
import { type CommandDefinition, type Context, confirm, stringOption } from '../command.ts';
import { resolveConnection } from '../config/resolve.ts';
import { CliError } from '../errors.ts';
import { instant } from './shared/input.ts';
import { attribute, ID, LIST_OPTIONS, runList } from './shared/lists.ts';
import { resolveUser } from './shared/refs.ts';
import { call, callOne } from './shared/request.ts';
import { segment } from './shared/segments.ts';
import { requireSession } from './shared/session.ts';

export const DEFAULT_EXPIRES_IN_DAYS = 30;
const DAY_MS = 86_400_000;

const USER_OPTION = { flags: '--user <user>', description: "a user's tokens (id or email; needs MANAGE_USERS)" };

async function basePath(ctx: Context, connection: Connection, user: string | undefined): Promise<string> {
  if (user === undefined) return '/api/me/tokens';
  const id = await resolveUser(ctx, connection, user, false);
  return `/api/admin/users/${segment(id, 'user id')}/tokens`;
}

export const listTokens: CommandDefinition = {
  group: 'tokens',
  name: 'list',
  summary: 'List personal access tokens (never the tokens themselves)',
  arguments: [],
  options: [USER_OPTION, ...LIST_OPTIONS],
  dangerous: false,
  requiresSession: true,
  examples: [{ command: 'kelta tokens list', description: 'your personal access tokens' }],
  async run(ctx, _args, options) {
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const path = await basePath(ctx, connection, stringOption(options, 'user'));
    return runList(ctx, connection, path, new URLSearchParams(), options, [
      ID,
      attribute('name'),
      attribute('tokenPrefix'),
      attribute('createdAt'),
      attribute('expiresAt'),
      attribute('lastUsedAt'),
    ]);
  },
};

/** C27: `--expires-at` as given, else now plus `--expires-in` days (default 30). */
export function expiresAtOf(options: Readonly<Record<string, unknown>>, now: number): string {
  const at = stringOption(options, 'expiresAt');
  const days = stringOption(options, 'expiresIn');
  if (at !== undefined && days !== undefined) {
    throw new CliError('INVALID_ARGUMENTS', 'pass --expires-at or --expires-in, not both');
  }
  if (at !== undefined) return instant(at, '--expires-at');
  if (days !== undefined && !/^[1-9]\d{0,5}$/.test(days)) {
    throw new CliError('INVALID_ARGUMENTS', '--expires-in is a whole number of days, at least 1');
  }
  return new Date(now + Number(days ?? DEFAULT_EXPIRES_IN_DAYS) * DAY_MS).toISOString();
}

export const createToken: CommandDefinition = {
  group: 'tokens',
  name: 'create',
  summary: 'Mint a personal access token; it is shown once',
  arguments: [],
  options: [
    { flags: '--name <name>', description: "the token's name (required)" },
    { flags: '--expires-at <instant>', description: 'when it expires (RFC 3339)' },
    { flags: '--expires-in <days>', description: `days until it expires (default ${DEFAULT_EXPIRES_IN_DAYS})` },
    USER_OPTION,
    { flags: '--yes', description: 'with --user: do not ask before minting a token that acts as the user' },
  ],
  dangerous: true,
  requiresSession: true,
  examples: [
    {
      command: 'kelta tokens create --name <name> --expires-in 30',
      description: 'mint a token for yourself; it is printed once',
    },
    {
      command: 'kelta tokens create --name <name> --user <email> --yes',
      description: 'mint a token that acts as another user',
    },
  ],
  asks: (_args, options) => typeof options.user === 'string',
  async run(ctx, _args, options) {
    const name = stringOption(options, 'name');
    if (name === undefined || name.trim() === '') throw new CliError('INVALID_ARGUMENTS', '--name is required');
    const expiresAt = expiresAtOf(options, ctx.rt.now());
    const user = stringOption(options, 'user');
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    await requireSession(connection);
    if (user !== undefined) {
      await confirm(ctx, options.yes === true, `Mint a token that acts as ${user}?`);
    }
    const path = await basePath(ctx, connection, user);
    const doc = await callOne(ctx, connection, {
      method: 'POST',
      path,
      body: { data: { type: 'personal-access-tokens', attributes: { name, expiresAt } } },
    });
    const token = doc.data.attributes?.token;
    if (typeof token !== 'string' || token === '') throw new CliError('INVALID_RESPONSE', 'the answer holds no token');
    if (ctx.output === 'text') {
      ctx.rt.io.err(
        `token ${doc.data.id}, expires ${String(doc.data.attributes?.expiresAt ?? expiresAt)}: it is not shown again\n`,
      );
    }
    return { data: doc, text: token };
  },
};

export const revokeToken: CommandDefinition = {
  group: 'tokens',
  name: 'revoke',
  summary: 'Revoke a personal access token',
  arguments: [{ name: 'id', description: "the token's id (tokens list)", required: true }],
  options: [USER_OPTION, { flags: '--yes', description: 'do not ask first' }],
  dangerous: true,
  requiresSession: true,
  examples: [{ command: 'kelta tokens revoke <token-id> --yes', description: 'revoke one of your tokens' }],
  async run(ctx, args, options) {
    const raw = args[0] as string;
    const id = segment(raw, 'token id');
    await confirm(ctx, options.yes === true, `Revoke the token ${raw}?`);
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const path = await basePath(ctx, connection, stringOption(options, 'user'));
    await call(ctx, connection, { method: 'DELETE', path: `${path}/${id}` });
    return { data: { meta: { revoked: raw } }, text: `revoked token ${raw}` };
  },
};

export const TOKEN_COMMANDS: readonly CommandDefinition[] = [listTokens, createToken, revokeToken];
