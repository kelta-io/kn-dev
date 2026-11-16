/**
 * Where the CLI keeps its files (spec p5/19 C14): `$KN_CONFIG_DIR`, else `$XDG_CONFIG_HOME/kelta`,
 * else `~/.config/kelta`.
 */
import path from 'node:path';

import type { Runtime } from '../runtime.ts';

export function configDir(rt: Pick<Runtime, 'env' | 'process'>): string {
  const explicit = rt.env.KN_CONFIG_DIR?.trim();
  if (explicit !== undefined && explicit !== '') return path.resolve(explicit);
  const xdg = rt.env.XDG_CONFIG_HOME?.trim();
  if (xdg !== undefined && xdg !== '' && path.isAbsolute(xdg)) return path.join(xdg, 'kelta');
  return path.join(rt.process.homedir(), '.config', 'kelta');
}

export const CONFIG_FILE = 'config.json';
export const CREDENTIALS_DIR = 'credentials';
export const LOCKS_DIR = 'locks';
export const UPDATE_STAMP = 'update-check.json';
