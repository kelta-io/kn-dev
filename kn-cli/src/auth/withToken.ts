/**
 * `auth login --with-token` (spec p5/19 R4, C5, C6). Security path.
 *
 * Reads one line from standard input (no echo on a terminal), checks it with `GET /api/me`, and
 * records the PAT's id when exactly one `GET /api/me/tokens` row has its first 8 characters as
 * `tokenPrefix` (else `tokenId: null`). A PAT profile never refreshes.
 */
import type { BaseUrl } from '../config/baseUrl.ts';
import type { Config } from '../config/store.ts';
import type { PatRecord } from '../credentials/record.ts';
import type { SecretStore } from '../credentials/stores.ts';
import { ApiFailure, CliError } from '../errors.ts';
import { getJson } from '../http/api.ts';
import type { Verbose } from '../http/verbose.ts';
import type { Binding } from '../profiles/binding.ts';
import type { Runtime } from '../runtime.ts';
import { keepSession } from './login.ts';
import { environmentConnection } from './session.ts';

interface TokenRow {
  id?: unknown;
  attributes?: { tokenPrefix?: unknown };
}

/** The id of the one listed token whose prefix is the token's first 8 characters, else null. */
export function identifyPat(rows: readonly TokenRow[], token: string): string | null {
  const prefix = token.slice(0, 8);
  const matches = rows.filter((row) => row.attributes?.tokenPrefix === prefix && typeof row.id === 'string');
  return matches.length === 1 ? (matches[0]?.id as string) : null;
}

export async function readToken(rt: Pick<Runtime, 'io'>): Promise<string> {
  const line = (await rt.io.readSecretLine('Token: ')).trim();
  if (line === '' || /\s/.test(line))
    throw new CliError('INVALID_ARGUMENTS', '--with-token reads one token from standard input');
  return line;
}

export async function tokenLogin(
  rt: Runtime,
  log: Verbose,
  config: Config,
  input: { base: BaseUrl; binding: Binding; token: string; choose(): Promise<SecretStore> },
): Promise<{ profile: string; baseUrl: string; store: string; tokenId: string | null }> {
  const connection = environmentConnection(input.base, input.token);
  try {
    await getJson(rt, connection, log, '/api/me');
  } catch (error) {
    if (error instanceof ApiFailure && error.status === 401) {
      throw new CliError('TOKEN_INVALID', `${input.base.value} refused the token`);
    }
    throw error;
  }
  const list = await getJson<{ data?: TokenRow[] }>(rt, connection, log, '/api/me/tokens');
  const tokenId = identifyPat(Array.isArray(list.data) ? list.data : [], input.token);
  const store = await input.choose();
  const record: PatRecord = { kind: 'pat', token: input.token, tokenId };
  await keepSession(rt, {
    config,
    binding: input.binding,
    store,
    record,
    profile: { baseUrl: input.base.value, issuer: null, clientId: null, method: 'pat' },
    revokeNew: async () => {},
  });
  return { profile: input.binding.name, baseUrl: input.base.value, store: store.kind, tokenId };
}
