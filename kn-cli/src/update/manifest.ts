/**
 * The served build's manifest, `/cli/manifest.json` (spec p5/19 Terms, C22, C26; kn-protocol
 * `schemas/cli/manifest.v1.json`). Security path (`src/update/**`).
 */
import { CliError } from '../errors.ts';
import { exchange, LostAnswer } from '../http/fetch.ts';
import type { Runtime } from '../runtime.ts';

export interface ManifestTarget {
  path: string;
  sha256: string;
  size: number;
}

export interface Manifest {
  manifestVersion: 1;
  version: string;
  commit: string;
  builtAt: string;
  targets: Record<string, ManifestTarget>;
}

const SEMVER = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;

function invalid(detail: string): CliError {
  return new CliError('INVALID_RESPONSE', `/cli/manifest.json: ${detail}`);
}

/**
 * C26: a release file's path is path-absolute, under `/cli/releases/`, with no `.` or `..` segment,
 * no empty segment, no percent-encoding, query, fragment or backslash.
 */
export function checkReleasePath(path: string): string {
  const ok =
    path.startsWith('/cli/releases/') &&
    !/[%?#\\\s]/.test(path) &&
    !path.includes('//') &&
    path
      .split('/')
      .slice(1)
      .every((segment) => segment !== '' && segment !== '.' && segment !== '..');
  if (!ok) throw invalid(`the path ${JSON.stringify(path)} is not a file under /cli/releases/`);
  return path;
}

export function parseManifest(raw: unknown): Manifest {
  if (typeof raw !== 'object' || raw === null) throw invalid('not an object');
  const m = raw as Record<string, unknown>;
  if (m.manifestVersion !== 1) throw invalid('manifestVersion is not 1');
  if (typeof m.version !== 'string' || !SEMVER.test(m.version)) throw invalid('version is not a semantic version');
  if (typeof m.commit !== 'string' || !/^[0-9a-f]{40}$/.test(m.commit)) throw invalid('commit is not a full commit');
  if (typeof m.builtAt !== 'string' || Number.isNaN(Date.parse(m.builtAt))) throw invalid('builtAt is not a time');
  if (typeof m.targets !== 'object' || m.targets === null) throw invalid('targets is not an object');
  const targets: Record<string, ManifestTarget> = {};
  for (const [target, value] of Object.entries(m.targets)) {
    const t = (value ?? {}) as Record<string, unknown>;
    if (typeof t.path !== 'string') throw invalid(`${target} has no path`);
    if (typeof t.sha256 !== 'string' || !/^[0-9a-f]{64}$/.test(t.sha256)) throw invalid(`${target} has no sha256`);
    if (typeof t.size !== 'number' || !Number.isInteger(t.size) || t.size <= 0) throw invalid(`${target} has no size`);
    targets[target] = { path: checkReleasePath(t.path), sha256: t.sha256, size: t.size };
  }
  return { manifestVersion: 1, version: m.version, commit: m.commit, builtAt: m.builtAt, targets };
}

/** Reads `<origin>/cli/manifest.json`: no `Authorization`, no redirect. */
export async function fetchManifest(rt: Pick<Runtime, 'fetch'>, origin: string, timeoutMs = 30_000): Promise<Manifest> {
  let answer: Awaited<ReturnType<typeof exchange>>;
  try {
    answer = await exchange(rt, `${origin}/cli/manifest.json`, {
      method: 'GET',
      headers: { Accept: 'application/json' },
      timeoutMs,
    });
  } catch (error) {
    if (error instanceof LostAnswer)
      throw new CliError('NETWORK_ERROR', `${origin}/cli/manifest.json: ${error.message}`);
    throw error;
  }
  if (answer.status !== 200)
    throw new CliError('INVALID_RESPONSE', `${origin}/cli/manifest.json answered ${answer.status}`);
  let raw: unknown;
  try {
    raw = JSON.parse(answer.text());
  } catch {
    throw invalid('not JSON');
  }
  return parseManifest(raw);
}

/** -1, 0 or 1. */
export function compareVersions(a: string, b: string): number {
  const pa = a.split(/[.+-]/).slice(0, 3).map(Number);
  const pb = b.split(/[.+-]/).slice(0, 3).map(Number);
  for (let i = 0; i < 3; i += 1) {
    const x = pa[i] ?? 0;
    const y = pb[i] ?? 0;
    if (Number.isNaN(x) || Number.isNaN(y)) return 0;
    if (x !== y) return x < y ? -1 : 1;
  }
  return 0;
}
