/**
 * Sign-out (spec p5/19 R9, C6, C8). Security path.
 *
 * An OAuth profile sends its refresh token (else its access token) to the issuer's
 * `revocation_endpoint` as the public client (RFC 7009; the whole grant ends), then deletes the
 * record. A PAT profile deletes the record; with `--revoke` it first revokes the PAT by its id
 * (`DELETE /api/me/tokens/{id}`), and refuses `PAT_NOT_IDENTIFIED` (deleting nothing) when the
 * sign-in could not identify it. A failed revocation still deletes the local record, says so and
 * exits 1.
 */
import { readBaseUrl } from '../config/baseUrl.ts';
import type { Profile } from '../config/store.ts';
import type { SecretStore } from '../credentials/stores.ts';
import { CliError } from '../errors.ts';
import { sendApi } from '../http/api.ts';
import type { Verbose } from '../http/verbose.ts';
import type { Runtime } from '../runtime.ts';
import { discover } from './issuer.ts';
import { revoke } from './oauth.ts';
import { environmentConnection } from './session.ts';

export interface SignOutOutcome {
  /** A record was there. */
  hadSession: boolean;
  /** The server-side credential was revoked. */
  revoked: boolean;
}

async function revokeOAuth(
  rt: Pick<Runtime, 'fetch'>,
  log: Verbose,
  profile: Profile,
  token: string,
  hint: 'refresh_token' | 'access_token',
): Promise<boolean> {
  if (profile.issuer === null || profile.clientId === null) return false;
  try {
    const endpoints = await discover(rt, profile.issuer);
    if (endpoints.revocation === null) return false;
    return await revoke(rt, log, { revocationEndpoint: endpoints.revocation, clientId: profile.clientId, token, hint });
  } catch {
    return false;
  }
}

export async function signOut(
  rt: Pick<Runtime, 'fetch'>,
  log: Verbose,
  input: { name: string; profile: Profile; store: SecretStore; revokePat: boolean },
): Promise<SignOutOutcome> {
  const { profile, store } = input;
  const record = await store.read(profile.id);
  if (record === null) return { hadSession: false, revoked: false };
  let revoked: boolean;
  if (record.kind === 'oauth') {
    const token = record.refreshToken ?? record.accessToken;
    revoked = await revokeOAuth(
      rt,
      log,
      profile,
      token,
      record.refreshToken === undefined ? 'access_token' : 'refresh_token',
    );
  } else if (input.revokePat) {
    if (record.tokenId === null) {
      throw new CliError(
        'PAT_NOT_IDENTIFIED',
        `the profile ${input.name}'s token could not be identified at sign-in; revoke it in the app, then run kelta auth logout`,
      );
    }
    const connection = environmentConnection(readBaseUrl(profile.baseUrl), record.token);
    try {
      const answer = await sendApi(rt, connection, log, {
        method: 'DELETE',
        path: `/api/me/tokens/${encodeURIComponent(record.tokenId)}`,
      });
      revoked = (answer.status >= 200 && answer.status < 300) || answer.status === 404;
    } catch {
      revoked = false;
    }
  } else {
    revoked = false;
  }
  await store.delete(profile.id);
  const mustRevoke = record.kind === 'oauth' || input.revokePat;
  if (mustRevoke && !revoked) {
    throw new CliError(
      'REVOCATION_FAILED',
      `the session of ${input.name} was deleted here, but the server did not confirm its revocation; it may stay valid until it expires`,
    );
  }
  return { hadSession: true, revoked };
}
