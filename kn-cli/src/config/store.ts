/**
 * The config file, `<config dir>/config.json` (spec p5/19 Terms, C7, C13, C14, C27). It holds no
 * secret: each profile names the store that holds its secret record, keyed by the profile id.
 * It is written like a credential file (`0600`, exclusive temporary file and rename) and read
 * with the same checks.
 */

import { ensurePrivateDir, readPrivateFile, writePrivateFile } from '../credentials/safeFs.ts';
import { CliError } from '../errors.ts';
import type { Runtime } from '../runtime.ts';
import { CONFIG_FILE, configDir } from './paths.ts';

export type StoreKind = 'keychain' | 'file';
export type StorePreference = 'auto' | StoreKind;
export type Method = 'oauth' | 'pat';

export interface Profile {
  /** A random UUID; the secret store is keyed by it, so a rename moves no secret. */
  id: string;
  /** `<origin>/<slug>`. */
  baseUrl: string;
  /** The tenant's issuer; null for a PAT profile. */
  issuer: string | null;
  /** The OAuth client; null for a PAT profile. */
  clientId: string | null;
  method: Method;
  store: StoreKind;
}

export interface Config {
  version: 1;
  defaultProfile: string | null;
  credentialStore?: StorePreference;
  updateCheck?: boolean;
  profiles: Record<string, Profile>;
}

/** C7: 1–64 characters of `[A-Za-z0-9._-]`. */
export const PROFILE_NAME = /^[A-Za-z0-9._-]{1,64}$/;

export function checkProfileName(name: string): string {
  if (!PROFILE_NAME.test(name) || name === '.' || name === '..') {
    throw new CliError('INVALID_ARGUMENTS', `a profile name is 1-64 characters of [A-Za-z0-9._-]: '${name}'`);
  }
  return name;
}

export function emptyConfig(): Config {
  return { version: 1, defaultProfile: null, profiles: {} };
}

function invalid(detail: string): CliError {
  return new CliError('INVALID_ARGUMENTS', `config.json: ${detail}`);
}

function parseProfile(name: string, value: unknown): Profile {
  if (typeof value !== 'object' || value === null) throw invalid(`profile ${name} is not an object`);
  const p = value as Record<string, unknown>;
  const str = (key: string): string => {
    const v = p[key];
    if (typeof v !== 'string' || v === '') throw invalid(`profile ${name} has no ${key}`);
    return v;
  };
  const nullable = (key: string): string | null => (p[key] === null || p[key] === undefined ? null : str(key));
  const method = str('method');
  const store = str('store');
  if (method !== 'oauth' && method !== 'pat') throw invalid(`profile ${name} has method ${method}`);
  if (store !== 'keychain' && store !== 'file') throw invalid(`profile ${name} has store ${store}`);
  const id = str('id');
  if (!/^[0-9a-f-]{36}$/.test(id)) throw invalid(`profile ${name} has a malformed id`);
  return { id, baseUrl: str('baseUrl'), issuer: nullable('issuer'), clientId: nullable('clientId'), method, store };
}

export function parseConfig(text: string): Config {
  let raw: unknown;
  try {
    raw = JSON.parse(text);
  } catch {
    throw invalid('is not JSON');
  }
  if (typeof raw !== 'object' || raw === null) throw invalid('is not an object');
  const c = raw as Record<string, unknown>;
  const config = emptyConfig();
  const profiles = c.profiles ?? {};
  if (typeof profiles !== 'object' || profiles === null) throw invalid('profiles is not an object');
  for (const [name, value] of Object.entries(profiles)) {
    if (!PROFILE_NAME.test(name)) throw invalid(`profile name ${name}`);
    config.profiles[name] = parseProfile(name, value);
  }
  if (typeof c.defaultProfile === 'string' && config.profiles[c.defaultProfile] !== undefined) {
    config.defaultProfile = c.defaultProfile;
  }
  if (c.credentialStore !== undefined) {
    if (c.credentialStore !== 'auto' && c.credentialStore !== 'keychain' && c.credentialStore !== 'file') {
      throw invalid('credentialStore is auto, keychain or file');
    }
    config.credentialStore = c.credentialStore;
  }
  if (c.updateCheck !== undefined) {
    if (typeof c.updateCheck !== 'boolean') throw invalid('updateCheck is true or false');
    config.updateCheck = c.updateCheck;
  }
  return config;
}

export function loadConfig(rt: Pick<Runtime, 'env' | 'process'>): Config {
  const dir = configDir(rt);
  const text = readPrivateFile([dir], CONFIG_FILE, rt.process.uid());
  return text === null ? emptyConfig() : parseConfig(text);
}

export function saveConfig(rt: Pick<Runtime, 'env' | 'process'>, config: Config): void {
  const dir = configDir(rt);
  ensurePrivateDir(dir, rt.process.uid());
  writePrivateFile(dir, CONFIG_FILE, `${JSON.stringify(config, null, 2)}\n`, rt.process.uid());
}

export function newProfileId(rt: Pick<Runtime, 'random'>): string {
  const bytes = rt.random(16);
  bytes[6] = ((bytes[6] ?? 0) & 0x0f) | 0x40;
  bytes[8] = ((bytes[8] ?? 0) & 0x3f) | 0x80;
  const hex = Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}
