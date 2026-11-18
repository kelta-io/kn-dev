/**
 * C4: a credential-issuing command needs a session. A PAT connection (a PAT profile, or
 * `KN_API_TOKEN` holding a `klt_` token) is refused `SESSION_REQUIRED` before any request: the
 * platform refuses a PAT these routes anyway (spec p2/01 C2, p2/17).
 */
import type { Connection } from '../../auth/session.ts';
import { CliError } from '../../errors.ts';

export const PAT_PREFIX = 'klt_';

export async function isPatConnection(connection: Connection): Promise<boolean> {
  if (connection.profile !== null) return connection.profile.method === 'pat';
  // An environment connection: its token is the variable's value, read with no request.
  return (await connection.token()).startsWith(PAT_PREFIX);
}

export async function requireSession(connection: Connection): Promise<void> {
  if (await isPatConnection(connection)) {
    throw new CliError(
      'SESSION_REQUIRED',
      'sign in with `kelta auth login`: a personal access token cannot issue credentials',
    );
  }
}
