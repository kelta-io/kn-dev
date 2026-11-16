/**
 * Opens the system browser on the sign-in URL (spec p5/19 R2, C15). Security path.
 *
 * The opener is spawned without a shell, with the URL as one argument, and with the CLI's
 * environment minus `KN_API_TOKEN`, so no credential reaches a child process.
 */
import type { Runtime } from '../runtime.ts';

/** The opener command for a platform, or null (no browser: the URL is printed only). */
export function openerOf(platform: string): string | null {
  if (platform === 'darwin') return 'open';
  if (platform === 'linux' || platform === 'freebsd' || platform === 'openbsd') return 'xdg-open';
  return null;
}

/** The environment a child process gets. */
export function childEnv(env: Runtime['env']): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [name, value] of Object.entries(env)) {
    if (value !== undefined && name !== 'KN_API_TOKEN') out[name] = value;
  }
  return out;
}

/** `true` when an opener was started (it may still fail on its own). */
export function openBrowser(rt: Pick<Runtime, 'env' | 'process'>, url: string): boolean {
  const opener = openerOf(rt.process.platform);
  if (opener === null) return false;
  try {
    rt.process.spawnDetached(opener, [url], childEnv(rt.env));
    return true;
  } catch {
    return false;
  }
}
