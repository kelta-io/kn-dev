/**
 * The system permission each `GET` operation needs, read from the contract (kn-dev spec p8/23
 * R23): kn-protocol's `generated/agent-surface.json` carries every operation's `x-kn-agent` gate.
 * An activity source whose path names a gated operation is asked only by a caller who holds that
 * permission, so the feed never asks, and never shows an error for, what the caller may not read.
 * No list is kept by hand: this writes `packages/blocks/src/activity-gates.json`.
 *
 *   node scripts/activity-gates.ts          # write
 *   node scripts/activity-gates.ts --check  # fail when the file is stale
 */
import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
/** The contract's generated surface; absent in the exported SDK mirror, which has no kn-protocol tree. */
export const SURFACE = join(root, 'kn-protocol', 'generated', 'agent-surface.json');
const OUT = join(root, 'kn-sdk-web', 'packages', 'blocks', 'src', 'activity-gates.json');

interface Operation {
  readonly method: string;
  readonly path: string;
  readonly gate?: unknown;
}

/** A path with every `{placeholder}` as `{}`, the key `activity.ts` looks a source's path up by. */
export function shape(path: string): string {
  return path.replaceAll(/\{[^}]*\}/g, '{}');
}

export function gates(): Record<string, string> {
  const surface = JSON.parse(readFileSync(SURFACE, 'utf8')) as {
    readonly operations: readonly Operation[];
  };
  const out: Record<string, string> = {};
  for (const { method, path, gate } of surface.operations) {
    const system = (gate as { readonly system?: unknown } | undefined)?.system;
    if (method === 'GET' && typeof system === 'string') {
      out[shape(path)] = system;
    }
  }
  return Object.fromEntries(Object.entries(out).sort(([a], [b]) => a.localeCompare(b)));
}

if (import.meta.main) {
  const text = `${JSON.stringify(gates(), null, 2)}\n`;
  if (process.argv.includes('--check')) {
    if (readFileSync(OUT, 'utf8') !== text) {
      console.error('activity-gates.json is stale: run `node scripts/activity-gates.ts`');
      process.exit(1);
    }
  } else {
    writeFileSync(OUT, text);
  }
}
