/**
 * Requests to kn-identity's JSON:API routes on the issuer base (kn-dev spec p5/21 C3; kn-protocol
 * `openapi/identity/admin.yaml`). Security path: beside `api.ts`, the only other code that attaches
 * the session's token.
 *
 * - The issuer is the one the profile recorded at sign-in (spec p5/19 C2), never an argument. An
 *   environment connection (`KN_BASE_URL` with `KN_API_TOKEN`) has none: it reads
 *   `<origin>/cli/config.json` and the issuer's discovery as `auth login` does, and a discovery that
 *   names another issuer is `ISSUER_MISMATCH`.
 * - The path is one of the closed set below, joined under the issuer.
 * - No redirect is followed and every call has a deadline (`fetch.ts`); `--verbose` prints the
 *   request line and headers with `Authorization` redacted, never a body (the answers carry links).
 * - A `401` refreshes once and resends once, as `api.ts` does.
 */
import { chooseIssuer, discover } from '../auth/issuer.ts';
import type { Connection } from '../auth/session.ts';
import { isSecureUrl } from '../config/baseUrl.ts';
import { CliError } from '../errors.ts';
import type { Runtime } from '../runtime.ts';
import { failureOf, JSON_API } from './api.ts';
import { type Exchange, request } from './fetch.ts';
import type { Verbose } from './verbose.ts';

/** The issuer routes a command may call. */
export const ISSUER_ROUTES = ['user-invitations', 'admin-password-resets', 'claim-links'] as const;
export type IssuerRoute = (typeof ISSUER_ROUTES)[number];

/** The connection's issuer: the profile's recorded one, or the platform's for an environment connection. */
export async function issuerOf(rt: Pick<Runtime, 'fetch'>, connection: Connection): Promise<string> {
  const recorded = connection.profile?.issuer ?? null;
  if (recorded !== null) {
    if (!isSecureUrl(recorded)) {
      throw new CliError('ISSUER_MISMATCH', `the issuer ${recorded} is not https (http only on a loopback host)`);
    }
    return recorded.replace(/\/+$/, '');
  }
  const { issuer } = await chooseIssuer(rt, connection.base, {});
  await discover(rt, issuer);
  return issuer;
}

/** `POST <issuer>/<route>` with `body`; the `2xx` answer's JSON:API document, else the server's error. */
export async function postIssuer(
  rt: Pick<Runtime, 'fetch'>,
  connection: Connection,
  log: Verbose,
  route: IssuerRoute,
  body: unknown,
): Promise<unknown> {
  if (!(ISSUER_ROUTES as readonly string[]).includes(route)) {
    throw new CliError('INTERNAL_ERROR', `'${route}' is not an issuer route`);
  }
  const url = `${await issuerOf(rt, connection)}/${route}`;
  const text = JSON.stringify(body);
  const once = async (): Promise<Exchange> => {
    const headers: Record<string, string> = {
      Accept: JSON_API,
      'Content-Type': JSON_API,
      Authorization: `Bearer ${await connection.token()}`,
    };
    log.request('POST', url, headers);
    const answer = await request(rt, url, { method: 'POST', headers, body: text });
    log.answer(answer.status, answer.headers);
    return answer;
  };
  let answer = await once();
  if (answer.status === 401 && (await connection.refreshAfterUnauthorized())) answer = await once();
  if (answer.status < 200 || answer.status >= 300) throw failureOf(answer);
  try {
    return JSON.parse(answer.text());
  } catch {
    throw new CliError('INVALID_RESPONSE', `POST ${route} is not JSON`);
  }
}
