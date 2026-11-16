/**
 * Which issuer a sign-in uses (spec p5/19 C2). Security path.
 *
 * The platform says: `<origin>/cli/config.json` (`{issuerBase, clientId, version}`, kn-protocol
 * `schemas/cli/config.v1.json`); the issuer is `<issuerBase>/<slug>`. `--issuer` and `--client-id`
 * override. The issuer's discovery document must name that issuer, and every endpoint must be
 * `https` (or `http` on a loopback host), else `ISSUER_MISMATCH`, before any browser opens.
 */
import type { BaseUrl } from '../config/baseUrl.ts';
import { isSecureUrl } from '../config/baseUrl.ts';
import { CliError } from '../errors.ts';
import { jsonOf, request } from '../http/fetch.ts';
import type { Runtime } from '../runtime.ts';

export interface Endpoints {
  issuer: string;
  authorization: string;
  token: string;
  /** Absent when the issuer has none: sign-out then cannot revoke. */
  revocation: string | null;
}

export interface IssuerChoice {
  issuer: string;
  clientId: string;
}

const CLIENT_ID = /^[A-Za-z0-9._-]{1,128}$/;

function mismatch(detail: string): CliError {
  return new CliError('ISSUER_MISMATCH', detail);
}

function trimSlash(value: string): string {
  return value.replace(/\/+$/, '');
}

/** The issuer and client for a sign-in into `base`. */
export async function chooseIssuer(
  rt: Pick<Runtime, 'fetch'>,
  base: BaseUrl,
  overrides: { issuer?: string | undefined; clientId?: string | undefined },
): Promise<IssuerChoice> {
  let issuer = overrides.issuer === undefined ? undefined : trimSlash(overrides.issuer);
  let clientId = overrides.clientId;
  if (issuer === undefined || clientId === undefined) {
    const answer = await request(rt, `${base.origin}/cli/config.json`, {
      method: 'GET',
      headers: { Accept: 'application/json' },
    });
    if (answer.status !== 200) {
      throw new CliError(
        'INVALID_RESPONSE',
        `${base.origin}/cli/config.json answered ${answer.status}; pass --issuer and --client-id`,
      );
    }
    const config = jsonOf(answer, '/cli/config.json') as { issuerBase?: unknown; clientId?: unknown };
    if (typeof config.issuerBase !== 'string' || typeof config.clientId !== 'string') {
      throw new CliError('INVALID_RESPONSE', '/cli/config.json has no issuerBase or clientId');
    }
    issuer ??= `${trimSlash(config.issuerBase)}/${base.slug}`;
    clientId ??= config.clientId;
  }
  if (!isSecureUrl(issuer)) throw mismatch(`the issuer ${issuer} is not https (http only on a loopback host)`);
  if (!CLIENT_ID.test(clientId)) throw new CliError('INVALID_ARGUMENTS', `'${clientId}' is not a client id`);
  return { issuer, clientId };
}

/** Reads and checks `<issuer>/.well-known/openid-configuration`. */
export async function discover(rt: Pick<Runtime, 'fetch'>, issuer: string): Promise<Endpoints> {
  const answer = await request(rt, `${issuer}/.well-known/openid-configuration`, {
    method: 'GET',
    headers: { Accept: 'application/json' },
  });
  if (answer.status !== 200) throw mismatch(`the issuer ${issuer} has no discovery document (${answer.status})`);
  const doc = jsonOf(answer, 'the discovery document') as Record<string, unknown>;
  if (doc.issuer !== issuer) {
    throw mismatch(`the discovery document names the issuer ${String(doc.issuer)}, not ${issuer}`);
  }
  const endpoint = (name: string, required: boolean): string | null => {
    const value = doc[name];
    if (value === undefined && !required) return null;
    if (typeof value !== 'string' || !isSecureUrl(value)) {
      throw mismatch(`the discovery document's ${name} is not https (http only on a loopback host)`);
    }
    return value;
  };
  return {
    issuer,
    authorization: endpoint('authorization_endpoint', true) as string,
    token: endpoint('token_endpoint', true) as string,
    revocation: endpoint('revocation_endpoint', false),
  };
}
