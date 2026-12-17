/**
 * `auth switch <assignment-id>`'s token request (kn-dev spec p9/13 R22, R23; p9/02 R19, R20).
 * Security path.
 *
 * The switch is the refresh grant with one extension parameter, `org_assignment`: under the
 * profile's refresh lock, the stored record is read again and its refresh token is sent with the
 * id the user gave. kn-identity re-checks the id under the user lock (R20); the CLI checks only
 * its form, keeps no list of assignments and never sends a node id (R23).
 *
 * - `200`: the answer is stored as a refresh's is (`storeRefreshed`).
 * - `400 invalid_target`: `ASSIGNMENT_NOT_LIVE` (exit 2); nothing changed.
 * - `400 insufficient_user_authentication`, or a session with no refresh token: `STEP_UP_REQUIRED`
 *   (exit 2), naming `kelta auth login --select-account`; nothing changed.
 * - `400 invalid_grant`: the stored record is deleted, `SESSION_ENDED`, as a failed refresh.
 * - A lost answer: `SESSION_UNCERTAIN`, the record kept (never resent with the same token).
 */
import type { Profile } from '../config/store.ts';
import { acquireLock } from '../credentials/lock.ts';
import type { SecretStore } from '../credentials/stores.ts';
import { CliError } from '../errors.ts';
import type { Verbose } from '../http/verbose.ts';
import type { Runtime } from '../runtime.ts';
import { discover } from './issuer.ts';
import { refreshGrant } from './oauth.ts';
import { signInAgain, storeRefreshed } from './session.ts';

/** An assignment id is a UUID (kn-dev spec p9/02 R1); anything else is not sent. */
// biome-ignore lint/plugin: the refresh grant's org_assignment is a claim and stays a UUID (spec p10/09 R40).
const ASSIGNMENT_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export function isAssignmentId(value: string): boolean {
  return ASSIGNMENT_ID.test(value);
}

function stepUp(name: string, why: string): CliError {
  return new CliError(
    'STEP_UP_REQUIRED',
    `${why}; choose it at sign-in: kelta auth login --profile ${name} --select-account`,
  );
}

export interface SwitchOutcome {
  /** The access token's expiry after the switch. */
  accessExpiresAt: string;
}

export async function switchAssignment(
  rt: Pick<Runtime, 'env' | 'process' | 'fetch' | 'now' | 'sleep'>,
  log: Verbose,
  input: { name: string; profile: Profile; store: SecretStore; assignmentId: string },
): Promise<SwitchOutcome> {
  const { name, profile, store, assignmentId } = input;
  if (!isAssignmentId(assignmentId)) {
    throw new CliError('INVALID_ARGUMENTS', `${assignmentId} is not an assignment id (a UUID)`);
  }
  if (profile.method !== 'oauth' || profile.issuer === null || profile.clientId === null) {
    throw new CliError(
      'SESSION_REQUIRED',
      `the profile ${name} holds a personal access token; switching needs a browser sign-in: kelta auth login --profile ${name}`,
    );
  }
  const endpoints = await discover(rt, profile.issuer);
  const lock = await acquireLock(rt, profile.id);
  try {
    const record = await store.read(profile.id);
    if (record === null) {
      throw new CliError('AUTH_REQUIRED', `the profile ${name} has no session; ${signInAgain(name)}`);
    }
    if (record.kind !== 'oauth') {
      throw new CliError('SESSION_REQUIRED', `the profile ${name} holds a personal access token; ${signInAgain(name)}`);
    }
    if (record.refreshToken === undefined) {
      throw stepUp(name, 'the session has no refresh token, so it cannot switch in place');
    }
    const outcome = await refreshGrant(rt, log, {
      tokenEndpoint: endpoints.token,
      clientId: profile.clientId,
      refreshToken: record.refreshToken,
      orgAssignment: assignmentId,
    });
    switch (outcome.kind) {
      case 'refreshed':
        await storeRefreshed(rt, log, { name, profile, store, record: outcome.record, endpoints });
        return { accessExpiresAt: outcome.record.accessExpiresAt };
      case 'ended':
        await store.delete(profile.id).catch(() => false);
        throw new CliError(
          'SESSION_ENDED',
          `the session ended (signed out, revoked, idle or expired); ${signInAgain(name)}`,
        );
      case 'lost':
        throw new CliError(
          'SESSION_UNCERTAIN',
          'the switch answer was lost; the next command decides whether the session still holds',
        );
      case 'failed':
        if (outcome.status === 400 && outcome.error === 'invalid_target') {
          throw new CliError('ASSIGNMENT_NOT_LIVE', `${assignmentId} is not one of your live assignments`);
        }
        if (outcome.status === 400 && outcome.error === 'insufficient_user_authentication') {
          throw stepUp(name, 'that assignment needs a stronger sign-in than this session has');
        }
        throw new CliError('INVALID_RESPONSE', `the issuer refused the switch (${outcome.error ?? outcome.status})`);
    }
  } finally {
    lock.release();
  }
}
