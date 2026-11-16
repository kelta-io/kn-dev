/**
 * The passive update check (spec p5/19 R16, C27). Security path (`src/update/**`).
 *
 * At most once per 24 h per origin (`<config dir>/update-check.json`, written before the request),
 * only when stderr is a terminal, within 750 ms, one stderr line when the served build differs.
 * It never installs. `KN_UPDATE_CHECK=0` or `updateCheck: false` turn it off. The stamp holds
 * origins and times only. Any failure is silent.
 */
import type { BuildInfo } from '../build.ts';
import { configDir, UPDATE_STAMP } from '../config/paths.ts';
import { ensurePrivateDir, readPrivateFile, writePrivateFile } from '../credentials/safeFs.ts';
import type { Runtime } from '../runtime.ts';
import { fetchManifest } from './manifest.ts';

export const PASSIVE_TIMEOUT_MS = 750;
export const PASSIVE_INTERVAL_MS = 24 * 3600 * 1000;

type Stamp = Record<string, number>;

function readStamp(rt: Pick<Runtime, 'env' | 'process'>): Stamp {
  try {
    const text = readPrivateFile([configDir(rt)], UPDATE_STAMP, rt.process.uid());
    const raw = text === null ? {} : (JSON.parse(text) as { origins?: unknown }).origins;
    const out: Stamp = {};
    if (typeof raw === 'object' && raw !== null) {
      for (const [origin, at] of Object.entries(raw)) if (typeof at === 'number') out[origin] = at;
    }
    return out;
  } catch {
    return {};
  }
}

export function passiveEnabled(
  env: Runtime['env'],
  updateCheck: boolean | undefined,
  stderrIsTTY: boolean,
  build: BuildInfo,
): boolean {
  return stderrIsTTY && env.KN_UPDATE_CHECK?.trim() !== '0' && updateCheck !== false && build.release;
}

/** Runs the check for `origin` when it is due; resolves silently in every case. */
export async function passiveCheck(
  rt: Pick<Runtime, 'env' | 'process' | 'fetch' | 'io' | 'now'>,
  input: { origin: string; build: BuildInfo; updateCheck: boolean | undefined },
): Promise<void> {
  try {
    if (!passiveEnabled(rt.env, input.updateCheck, rt.io.stderrIsTTY, input.build)) return;
    const stamp = readStamp(rt);
    const last = stamp[input.origin];
    if (last !== undefined && rt.now() - last < PASSIVE_INTERVAL_MS) return;
    stamp[input.origin] = rt.now();
    const dir = configDir(rt);
    ensurePrivateDir(dir, rt.process.uid());
    writePrivateFile(dir, UPDATE_STAMP, `${JSON.stringify({ origins: stamp })}\n`, rt.process.uid());
    const manifest = await fetchManifest(rt, input.origin, PASSIVE_TIMEOUT_MS);
    if (manifest.version !== input.build.version || manifest.commit !== input.build.commit) {
      rt.io.err(
        `${input.origin} serves kelta ${manifest.version} (this is ${input.build.version}); run kelta update\n`,
      );
    }
  } catch {
    // offline, slow or refused: say nothing
  }
}
