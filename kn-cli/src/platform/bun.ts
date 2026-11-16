/**
 * The OS keychain through Bun's `Bun.secrets` (macOS Keychain, Linux Secret Service; spec p5/19
 * C13). Security path (`src/credentials/**` trusts what this returns).
 *
 * Bun answers `ERR_SECRETS_PLATFORM_ERROR` when no keychain service, session bus or library is
 * there: that, and only that, is "unavailable". Any other failure is the keychain's answer and is
 * passed on. A call that waits (an unlock prompt) is awaited, never timed out.
 */
import { type Keychain, KeychainUnavailable } from '../runtime.ts';

const SERVICE = 'kelta-cli';

interface BunSecrets {
  get(options: { service: string; name: string }): Promise<string | null>;
  set(options: { service: string; name: string; value: string }): Promise<void>;
  delete(options: { service: string; name: string }): Promise<boolean>;
}

function secrets(): BunSecrets | null {
  const bun = (globalThis as { Bun?: { secrets?: BunSecrets } }).Bun;
  return bun?.secrets ?? null;
}

function classify(error: unknown): never {
  const code = (error as { code?: unknown } | null)?.code;
  if (code === 'ERR_SECRETS_PLATFORM_ERROR') {
    throw new KeychainUnavailable(error instanceof Error ? error.message : String(error));
  }
  throw error;
}

export function bunKeychain(): Keychain {
  const api = secrets();
  const unavailable = (): never => {
    throw new KeychainUnavailable('this build has no keychain access (not running on Bun)');
  };
  return {
    async get(account) {
      if (api === null) return unavailable();
      return api.get({ service: SERVICE, name: account }).catch(classify);
    },
    async set(account, value) {
      if (api === null) return unavailable();
      await api.set({ service: SERVICE, name: account, value }).catch(classify);
    },
    async delete(account) {
      if (api === null) return unavailable();
      return api.delete({ service: SERVICE, name: account }).catch(classify);
    },
  };
}
