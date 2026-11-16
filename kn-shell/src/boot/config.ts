// Boot step 1 (spec p1/11 → Runtime config): `/ui/shell/config.json`, written by the image's
// entrypoint. The shell checks it again: a value it cannot trust stops boot.
import { isLoopbackHttp } from '../auth/issuer.ts';

export const CONFIG_PATH = '/ui/shell/config.json';

export interface ShellConfig {
  /** `KELTA_AUTH_ISSUER_URI`: the tenant issuer is `{issuerBase}/{slug}`. */
  readonly issuerBase: string;
  /** The SPA client (`kelta-platform` by default). */
  readonly clientId: string;
  /** The image's version. */
  readonly version: string;
}

export class ConfigError extends Error {
  override readonly name = 'ConfigError';
}

/** The rules of the entrypoint (and spec p1/09a): absolute https, or http on a loopback host. */
export function isValidIssuerBase(value: string): boolean {
  if (value.endsWith('/') || value.includes('?') || value.includes('#')) {
    return false;
  }
  let url: URL;
  try {
    url = new URL(value);
  } catch {
    return false;
  }
  if (url.username !== '' || url.password !== '' || url.hostname === '') {
    return false;
  }
  return url.protocol === 'https:' || isLoopbackHttp(url);
}

export function parseShellConfig(value: unknown): ShellConfig {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) {
    throw new ConfigError('config.json is not an object');
  }
  const { issuerBase, clientId, version } = value as Record<string, unknown>;
  if (typeof issuerBase !== 'string' || !isValidIssuerBase(issuerBase)) {
    throw new ConfigError('config.json has no valid issuerBase');
  }
  if (typeof clientId !== 'string' || !/^[A-Za-z0-9._-]{1,128}$/.test(clientId)) {
    throw new ConfigError('config.json has no valid clientId');
  }
  if (typeof version !== 'string' || version === '') {
    throw new ConfigError('config.json has no version');
  }
  return { issuerBase, clientId, version };
}

/** Loads and checks the runtime config; any failure is a `ConfigError` (the bootstrap error page). */
export async function loadShellConfig(fetchImpl: typeof fetch, timeoutMs: number): Promise<ShellConfig> {
  let body: unknown;
  try {
    const response = await fetchImpl(CONFIG_PATH, {
      headers: { Accept: 'application/json' },
      credentials: 'omit',
      cache: 'no-cache',
      signal: AbortSignal.timeout(timeoutMs),
    });
    if (!response.ok) {
      throw new ConfigError(`config.json answered ${response.status}`);
    }
    body = await response.json();
  } catch (error) {
    throw error instanceof ConfigError ? error : new ConfigError('config.json could not be loaded', { cause: error });
  }
  return parseShellConfig(body);
}

/** Boot step 2: PKCE needs `crypto.subtle`, which only a secure context has. */
export function hasSecureContext(scope: { isSecureContext?: boolean; crypto?: Crypto } = globalThis): boolean {
  return scope.isSecureContext === true && scope.crypto?.subtle !== undefined;
}
