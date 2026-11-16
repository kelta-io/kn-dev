/**
 * The token store (spec p5/19 C13, C14). Security path.
 *
 * - `file`: `<config dir>/credentials/<profile id>.json`, `0600` in a `0700` directory, one file
 *   per profile, written by exclusive temporary file and rename, read with the SSH-key checks.
 * - `keychain`: the OS keychain, service `kelta-cli`, account the profile id.
 *
 * The store is chosen per profile at sign-in and recorded in the profile, so a later command
 * reads only that store and never searches.
 */
import path from 'node:path';

import { CREDENTIALS_DIR, configDir } from '../config/paths.ts';
import type { StoreKind, StorePreference } from '../config/store.ts';
import { CliError } from '../errors.ts';
import { KeychainUnavailable, type Runtime } from '../runtime.ts';
import { parseRecord, type SecretRecord, serializeRecord } from './record.ts';
import { ensurePrivateDir, readPrivateFile, removeFile, writePrivateFile } from './safeFs.ts';

export interface SecretStore {
  readonly kind: StoreKind;
  read(profileId: string): Promise<SecretRecord | null>;
  write(profileId: string, record: SecretRecord): Promise<void>;
  /** `true` when a record was deleted. */
  delete(profileId: string): Promise<boolean>;
}

function recordName(profileId: string): string {
  if (!/^[0-9a-f-]{36}$/.test(profileId)) throw new Error('malformed profile id');
  return `${profileId}.json`;
}

export function fileStore(rt: Pick<Runtime, 'env' | 'process'>): SecretStore {
  const root = configDir(rt);
  const dir = path.join(root, CREDENTIALS_DIR);
  const uid = rt.process.uid();
  return {
    kind: 'file',
    async read(profileId) {
      const text = readPrivateFile([root, dir], recordName(profileId), uid);
      return text === null ? null : parseRecord(text);
    },
    async write(profileId, record) {
      ensurePrivateDir(root, uid);
      ensurePrivateDir(dir, uid);
      writePrivateFile(dir, recordName(profileId), serializeRecord(record), uid);
    },
    async delete(profileId) {
      return removeFile(path.join(dir, recordName(profileId)));
    },
  };
}

function unavailable(error: unknown): CliError {
  const why = error instanceof Error ? error.message : String(error);
  return new CliError(
    'CREDENTIAL_STORE_UNAVAILABLE',
    `no OS keychain answered (${why}); use --store file or KN_CREDENTIAL_STORE=file`,
  );
}

export function keychainStore(rt: Pick<Runtime, 'keychain'>): SecretStore {
  const wrap = async <T>(call: () => Promise<T>): Promise<T> => {
    try {
      return await call();
    } catch (error) {
      if (error instanceof KeychainUnavailable) throw unavailable(error);
      throw error;
    }
  };
  return {
    kind: 'keychain',
    read: (profileId) =>
      wrap(async () => {
        const text = await rt.keychain.get(profileId);
        return text === null ? null : parseRecord(text);
      }),
    write: (profileId, record) => wrap(() => rt.keychain.set(profileId, serializeRecord(record))),
    delete: (profileId) => wrap(() => rt.keychain.delete(profileId)),
  };
}

/** The store a profile recorded. */
export function storeOf(rt: Pick<Runtime, 'env' | 'process' | 'keychain'>, kind: StoreKind): SecretStore {
  return kind === 'file' ? fileStore(rt) : keychainStore(rt);
}

/** `KN_CREDENTIAL_STORE`, else the config's `credentialStore`, else `auto`. */
export function storePreference(env: Runtime['env'], configured: StorePreference | undefined): StorePreference {
  const value = env.KN_CREDENTIAL_STORE?.trim();
  if (value === undefined || value === '') return configured ?? 'auto';
  if (value === 'auto' || value === 'keychain' || value === 'file') return value;
  throw new CliError('INVALID_ARGUMENTS', 'KN_CREDENTIAL_STORE is auto, keychain or file');
}

/**
 * The store for a sign-in (C13). `auto` asks the keychain and waits for its answer, however late;
 * only "unavailable" selects the file, with one notice line on stderr. `keychain` fails instead.
 */
export async function chooseStore(
  rt: Pick<Runtime, 'env' | 'process' | 'keychain' | 'io'>,
  preference: StorePreference,
): Promise<SecretStore> {
  if (preference === 'file') return fileStore(rt);
  try {
    await rt.keychain.get('00000000-0000-4000-8000-000000000000');
    return keychainStore(rt);
  } catch (error) {
    if (!(error instanceof KeychainUnavailable)) throw error;
    if (preference === 'keychain') throw unavailable(error);
    rt.io.err(
      `notice: no OS keychain answered; the session is stored in a 0600 file under ${path.join(configDir(rt), CREDENTIALS_DIR)}\n`,
    );
    return fileStore(rt);
  }
}
