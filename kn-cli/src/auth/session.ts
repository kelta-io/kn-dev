/**
 * A profile's session (spec p5/19 C1, C5, C16, C17). Security path.
 *
 * - An OAuth record is refreshed before a request when its access token expires within
 *   `KN_CLI_REFRESH_SKEW_SECONDS` (default 60, 0–3600), and once after a `401`.
 * - A refresh holds the profile's lock and reads the record again first: a refresh token that
 *   changed meanwhile means another command refreshed, and its record is used as it is.
 * - `invalid_grant` deletes the record: `SESSION_ENDED`. A lost answer is never retried with the
 *   same token (a retry is a reuse): `SESSION_UNCERTAIN`, the record kept.
 * - A new record that cannot be written: the new refresh token is revoked (ending the family), the
 *   old record deleted, `CREDENTIAL_STORE_WRITE_FAILED`.
 * - A PAT record never refreshes (`tokenSession`, spec p2/10 H7).
 */
import type { BaseUrl } from '../config/baseUrl.ts';
import type { Profile } from '../config/store.ts';
import { acquireLock } from '../credentials/lock.ts';
import type { OAuthRecord, SecretRecord } from '../credentials/record.ts';
import type { SecretStore } from '../credentials/stores.ts';
import { CliError } from '../errors.ts';
import type { Verbose } from '../http/verbose.ts';
import type { Runtime } from '../runtime.ts';
import { discover, type Endpoints } from './issuer.ts';
import { refreshGrant, revoke } from './oauth.ts';

export const DEFAULT_SKEW_SECONDS = 60;

export function skewSeconds(env: Runtime['env']): number {
  const raw = env.KN_CLI_REFRESH_SKEW_SECONDS?.trim();
  if (raw === undefined || raw === '') return DEFAULT_SKEW_SECONDS;
  const value = Number(raw);
  if (!Number.isInteger(value) || value < 0 || value > 3600) {
    throw new CliError('INVALID_ARGUMENTS', 'KN_CLI_REFRESH_SKEW_SECONDS is a whole number from 0 to 3600');
  }
  return value;
}

/** Where an API request goes and with what credential. */
export interface Connection {
  readonly base: BaseUrl;
  /** The profile's name, or null for an environment connection (C9). */
  readonly profileName: string | null;
  readonly profile: Profile | null;
  readonly store: SecretStore | null;
  /** The bearer token for the next request, refreshed when due. */
  token(): Promise<string>;
  /** After a `401`: one refresh. `true` when a new token is stored. */
  refreshAfterUnauthorized(): Promise<boolean>;
}

/** C9: `KN_BASE_URL` with `KN_API_TOKEN`; nothing read from or written to a store. */
export function environmentConnection(base: BaseUrl, token: string): Connection {
  return {
    base,
    profileName: null,
    profile: null,
    store: null,
    token: async () => token,
    refreshAfterUnauthorized: async () => false,
  };
}

export function signInAgain(name: string): string {
  return `sign in again: kelta auth login --profile ${name}`;
}

/**
 * Stores a refreshed record under the held lock. A record that cannot be written ends the new
 * family first, so the next command does not trip reuse detection (C17), then deletes the old
 * record: `CREDENTIAL_STORE_WRITE_FAILED`. Shared with the assignment switch (`switch.ts`).
 */
export async function storeRefreshed(
  rt: Pick<Runtime, 'fetch'>,
  log: Verbose,
  input: { name: string; profile: Profile; store: SecretStore; record: OAuthRecord; endpoints: Endpoints },
): Promise<void> {
  const { name, profile, store, record, endpoints } = input;
  try {
    await store.write(profile.id, record);
  } catch (error) {
    if (endpoints.revocation !== null && profile.clientId !== null) {
      const token = record.refreshToken ?? record.accessToken;
      const hint = record.refreshToken === undefined ? 'access_token' : 'refresh_token';
      await revoke(rt, log, { revocationEndpoint: endpoints.revocation, clientId: profile.clientId, token, hint });
    }
    await store.delete(profile.id).catch(() => false);
    const why = error instanceof Error ? error.message : String(error);
    throw new CliError(
      'CREDENTIAL_STORE_WRITE_FAILED',
      `the refreshed session could not be stored (${why}); ${signInAgain(name)}`,
    );
  }
}

export function profileConnection(
  rt: Pick<Runtime, 'env' | 'process' | 'fetch' | 'now' | 'sleep'>,
  log: Verbose,
  input: { name: string; profile: Profile; base: BaseUrl; store: SecretStore },
): Connection {
  const { name, profile, store } = input;
  const skewMs = skewSeconds(rt.env) * 1000;
  let current: SecretRecord | null | undefined;

  async function read(): Promise<SecretRecord> {
    current = await store.read(profile.id);
    if (current === null) {
      throw new CliError('AUTH_REQUIRED', `the profile ${name} has no session; ${signInAgain(name)}`);
    }
    return current;
  }

  async function ended(detail: string): Promise<never> {
    await store.delete(profile.id).catch(() => false);
    current = null;
    throw new CliError('SESSION_ENDED', `${detail}; ${signInAgain(name)}`);
  }

  /** Refreshes `seen` under the lock; resolves to the record to use. */
  async function refresh(seen: OAuthRecord): Promise<OAuthRecord> {
    if (seen.refreshToken === undefined) {
      return ended('the session has no refresh token and its access token has expired');
    }
    if (profile.issuer === null || profile.clientId === null) {
      throw new CliError('INVALID_ARGUMENTS', `the profile ${name} has no issuer`);
    }
    const endpoints = await discover(rt, profile.issuer);
    const lock = await acquireLock(rt, profile.id);
    try {
      const now = await store.read(profile.id);
      if (now === null || now.kind !== 'oauth') {
        throw new CliError('AUTH_REQUIRED', `the profile ${name} has no session; ${signInAgain(name)}`);
      }
      if (now.refreshToken !== seen.refreshToken) {
        // Another command refreshed while this one waited: use its record (C16).
        current = now;
        return now;
      }
      const outcome = await refreshGrant(rt, log, {
        tokenEndpoint: endpoints.token,
        clientId: profile.clientId,
        refreshToken: seen.refreshToken,
      });
      switch (outcome.kind) {
        case 'refreshed':
          try {
            await storeRefreshed(rt, log, { name, profile, store, record: outcome.record, endpoints });
          } catch (error) {
            current = null;
            throw error;
          }
          current = outcome.record;
          return outcome.record;
        case 'ended':
          return ended('the session ended (signed out, revoked, idle or expired)');
        case 'lost':
          throw new CliError(
            'SESSION_UNCERTAIN',
            'the refresh answer was lost; the next command decides whether the session still holds',
          );
        case 'failed':
          throw new CliError('INVALID_RESPONSE', `the issuer refused the refresh (${outcome.error ?? outcome.status})`);
      }
    } finally {
      lock.release();
    }
  }

  return {
    base: input.base,
    profileName: name,
    profile,
    store,
    async token() {
      const record = await read();
      if (record.kind === 'pat') return record.token;
      const expiresAt = Date.parse(record.accessExpiresAt);
      if (Number.isNaN(expiresAt) || expiresAt - rt.now() <= skewMs) {
        return (await refresh(record)).accessToken;
      }
      return record.accessToken;
    },
    async refreshAfterUnauthorized() {
      const record = current ?? (await read());
      if (record === null || record.kind === 'pat') return false;
      if (record.refreshToken === undefined) return false;
      await refresh(record);
      return true;
    },
  };
}
