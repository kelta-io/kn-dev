/**
 * The issuer's token and revocation endpoints, as the public client (spec p5/19 C1, C6, C16,
 * C17; the switch's refresh, kn-dev spec p9/02 R19). Security path. Bodies are never printed (C15).
 */

import type { OAuthRecord } from '../credentials/record.ts';
import { CliError } from '../errors.ts';
import { exchange, LostAnswer } from '../http/fetch.ts';
import type { Verbose } from '../http/verbose.ts';
import type { Runtime } from '../runtime.ts';

/** C16: the refresh request's deadline, well under the lock's stale age. */
export const TOKEN_REQUEST_TIMEOUT_MS = 10_000;

const FORM = { 'Content-Type': 'application/x-www-form-urlencoded', Accept: 'application/json' };

function form(fields: Record<string, string>): string {
  return new URLSearchParams(fields).toString();
}

/** A token answer as a secret record. */
export function recordOf(answer: unknown, now: number): OAuthRecord {
  const a = (answer ?? {}) as Record<string, unknown>;
  if (typeof a.access_token !== 'string' || a.access_token === '') {
    throw new CliError('INVALID_RESPONSE', 'the token answer has no access token');
  }
  const expiresIn = typeof a.expires_in === 'number' && a.expires_in > 0 ? a.expires_in : 300;
  const record: OAuthRecord = {
    kind: 'oauth',
    accessToken: a.access_token,
    accessExpiresAt: new Date(now + expiresIn * 1000).toISOString(),
  };
  if (typeof a.refresh_token === 'string' && a.refresh_token !== '') record.refreshToken = a.refresh_token;
  return record;
}

function oauthError(text: string): string | null {
  try {
    const value = (JSON.parse(text) as { error?: unknown }).error;
    return typeof value === 'string' ? value : null;
  } catch {
    return null;
  }
}

/** The code flow's token request. */
export async function exchangeCode(
  rt: Pick<Runtime, 'fetch' | 'now'>,
  log: Verbose,
  input: { tokenEndpoint: string; clientId: string; code: string; verifier: string; redirectUri: string },
): Promise<OAuthRecord> {
  let answer: Awaited<ReturnType<typeof exchange>>;
  try {
    answer = await exchange(rt, input.tokenEndpoint, {
      method: 'POST',
      headers: FORM,
      body: form({
        grant_type: 'authorization_code',
        code: input.code,
        redirect_uri: input.redirectUri,
        client_id: input.clientId,
        code_verifier: input.verifier,
      }),
      timeoutMs: TOKEN_REQUEST_TIMEOUT_MS,
    });
  } catch (error) {
    log.issuer('POST', input.tokenEndpoint, null);
    if (error instanceof LostAnswer) throw new CliError('NETWORK_ERROR', `the token request failed: ${error.message}`);
    throw error;
  }
  log.issuer('POST', input.tokenEndpoint, answer.status);
  if (answer.status !== 200) {
    throw new CliError(
      'AUTHORIZATION_DENIED',
      `the issuer refused the code (${oauthError(answer.text()) ?? answer.status})`,
    );
  }
  let body: unknown;
  try {
    body = JSON.parse(answer.text());
  } catch {
    throw new CliError('INVALID_RESPONSE', 'the token answer is not JSON');
  }
  return recordOf(body, rt.now());
}

export type RefreshOutcome =
  | { kind: 'refreshed'; record: OAuthRecord }
  /** `invalid_grant`: the family is gone (sign-out, reuse, idle, max age). */
  | { kind: 'ended' }
  /** Sent, and the answer was lost: never retried with the same token (C17). */
  | { kind: 'lost' }
  | { kind: 'failed'; status: number; error: string | null };

export async function refreshGrant(
  rt: Pick<Runtime, 'fetch' | 'now'>,
  log: Verbose,
  input: {
    tokenEndpoint: string;
    clientId: string;
    refreshToken: string;
    /** kn-dev spec p9/02 R19: the switch's extension parameter, the target assignment's id. */
    orgAssignment?: string;
  },
): Promise<RefreshOutcome> {
  const fields: Record<string, string> = {
    grant_type: 'refresh_token',
    refresh_token: input.refreshToken,
    client_id: input.clientId,
  };
  if (input.orgAssignment !== undefined) fields.org_assignment = input.orgAssignment;
  let answer: Awaited<ReturnType<typeof exchange>>;
  try {
    answer = await exchange(rt, input.tokenEndpoint, {
      method: 'POST',
      headers: FORM,
      body: form(fields),
      timeoutMs: TOKEN_REQUEST_TIMEOUT_MS,
    });
  } catch (error) {
    log.issuer('POST', input.tokenEndpoint, null);
    if (error instanceof LostAnswer) return { kind: 'lost' };
    throw error;
  }
  log.issuer('POST', input.tokenEndpoint, answer.status);
  if (answer.status === 200) {
    let body: unknown;
    try {
      body = JSON.parse(answer.text());
    } catch {
      return { kind: 'lost' };
    }
    return { kind: 'refreshed', record: recordOf(body, rt.now()) };
  }
  const error = oauthError(answer.text());
  if (answer.status === 400 && error === 'invalid_grant') return { kind: 'ended' };
  return { kind: 'failed', status: answer.status, error };
}

/** RFC 7009 revocation as the public client. `true` when the issuer answered `200`. */
export async function revoke(
  rt: Pick<Runtime, 'fetch'>,
  log: Verbose,
  input: { revocationEndpoint: string; clientId: string; token: string; hint: 'refresh_token' | 'access_token' },
): Promise<boolean> {
  try {
    const answer = await exchange(rt, input.revocationEndpoint, {
      method: 'POST',
      headers: FORM,
      body: form({ token: input.token, token_type_hint: input.hint, client_id: input.clientId }),
      timeoutMs: TOKEN_REQUEST_TIMEOUT_MS,
    });
    log.issuer('POST', input.revocationEndpoint, answer.status);
    return answer.status === 200;
  } catch {
    log.issuer('POST', input.revocationEndpoint, null);
    return false;
  }
}
