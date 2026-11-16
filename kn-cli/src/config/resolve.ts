/**
 * Which connection a command uses (spec p5/19 R7, R11, C9): `--profile`, else `KN_PROFILE`, else
 * an environment connection (`KN_BASE_URL` with `KN_API_TOKEN`, no profile on disk), else the
 * config's default. `KN_BASE_URL` alone, or no profile at all, is `AUTH_REQUIRED` before any
 * request.
 */
import { type Connection, environmentConnection, profileConnection } from '../auth/session.ts';
import { storeOf } from '../credentials/stores.ts';
import { CliError } from '../errors.ts';
import type { Verbose } from '../http/verbose.ts';
import type { Runtime } from '../runtime.ts';
import { readBaseUrl } from './baseUrl.ts';
import { type Config, loadConfig, type Profile } from './store.ts';

export type Selection =
  | { kind: 'profile'; name: string; explicit: boolean }
  | { kind: 'environment'; baseUrl: string; token: string }
  | { kind: 'none'; reason: string };

function envValue(env: Runtime['env'], name: string): string | null {
  const value = env[name]?.trim();
  return value === undefined || value === '' ? null : value;
}

export function select(env: Runtime['env'], config: Config, profileFlag: string | undefined): Selection {
  if (profileFlag !== undefined) return { kind: 'profile', name: profileFlag, explicit: true };
  const named = envValue(env, 'KN_PROFILE');
  if (named !== null) return { kind: 'profile', name: named, explicit: true };
  const baseUrl = envValue(env, 'KN_BASE_URL');
  if (baseUrl !== null) {
    const token = envValue(env, 'KN_API_TOKEN');
    if (token === null) return { kind: 'none', reason: 'KN_BASE_URL is set without KN_API_TOKEN' };
    return { kind: 'environment', baseUrl, token };
  }
  if (config.defaultProfile !== null) return { kind: 'profile', name: config.defaultProfile, explicit: false };
  return { kind: 'none', reason: 'no profile is signed in; run kelta auth login --base-url <origin>/<slug>' };
}

export function profileOrFail(config: Config, name: string): Profile {
  const profile = config.profiles[name];
  if (profile === undefined) throw new CliError('PROFILE_NOT_FOUND', `no profile named ${name}`);
  return profile;
}

/** The connection of a command that needs a session. */
export function resolveConnection(
  rt: Pick<Runtime, 'env' | 'process' | 'fetch' | 'now' | 'sleep' | 'keychain'>,
  log: Verbose,
  profileFlag: string | undefined,
): Connection {
  const config = loadConfig(rt);
  const selection = select(rt.env, config, profileFlag);
  switch (selection.kind) {
    case 'none':
      throw new CliError('AUTH_REQUIRED', selection.reason);
    case 'environment':
      return environmentConnection(readBaseUrl(selection.baseUrl, 'KN_BASE_URL'), selection.token);
    case 'profile': {
      const profile = profileOrFail(config, selection.name);
      return profileConnection(rt, log, {
        name: selection.name,
        profile,
        base: readBaseUrl(profile.baseUrl, `the profile ${selection.name}'s base URL`),
        store: storeOf(rt, profile.store),
      });
    }
  }
}
