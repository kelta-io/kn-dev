// @vitest-environment node
/**
 * kn-dev spec ops/ui-portability R16, R17: the root `biome.json`'s `noRestrictedGlobals` override
 * keeps browser globals out of `@kn/blocks`' logic modules and the view runtime. Each case writes a
 * fixture file for a moment at a path the override does or does not cover and lints it with the
 * root config (Biome's `--stdin-file-path` mode reports no diagnostics), so the config itself is
 * under test, negative on purpose.
 */

import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

const root = fileURLToPath(new URL('../..', import.meta.url));
const biome = fileURLToPath(new URL('../../node_modules/.bin/biome', import.meta.url));

let serial = 0;

/** Biome's diagnostics for `source` as the file at `path` (relative to kn-dev's root, made unique). */
function lint(path: string, source: string): string {
  serial += 1;
  const unique = path.replace(/((?:\.test)?\.tsx?)$/, `-${process.pid}-${serial}$1`);
  const file = join(root, unique);
  const made = dirname(file);
  mkdirSync(made, { recursive: true });
  writeFileSync(file, source);
  try {
    const run = spawnSync(biome, ['lint', '--only=style/noRestrictedGlobals', unique], { cwd: root, encoding: 'utf8' });
    return `${run.stdout}${run.stderr}`;
  } finally {
    rmSync(file);
  }
}

const restricted = (output: string): boolean => output.includes('noRestrictedGlobals');

// The guard is kn-dev's root config: the exported mirror (`scripts/monorepo/export.sh
// kn-sdk-web`) has no `biome.json` above it, so there the cases have nothing to test.
const monorepo = existsSync(join(root, 'biome.json'));

const BLOCKS = 'kn-sdk-web/packages/blocks/src';

describe.skipIf(!monorepo)('blocks logic guard (R16)', () => {
  it('a blocks logic module naming window fails lint', () => {
    expect(
      restricted(lint(`${BLOCKS}/guard-fixture.ts`, 'export const width = (): number => window.innerWidth;\n')),
    ).toBe(true);
  });

  it('globalThis.localStorage fails', () => {
    const source = "export const read = (): string | null => globalThis.localStorage.getItem('k');\n";
    expect(restricted(lint(`${BLOCKS}/guard-fixture.ts`, source))).toBe(true);
  });

  it('self, location and MutationObserver fail', () => {
    for (const source of [
      'export const origin = (): string => self.origin;\n',
      'export const path = (): string => location.pathname;\n',
      'export const watch = (): unknown => new MutationObserver(() => undefined);\n',
      "export const read = (): string | null => sessionStorage.getItem('k');\n",
    ]) {
      expect(restricted(lint(`${BLOCKS}/guard-fixture.ts`, source)), source).toBe(true);
    }
  });

  it('a view-runtime component naming document fails', () => {
    const source = 'export function Title(): null {\n  document.title = "x";\n  return null;\n}\n';
    expect(restricted(lint(`${BLOCKS}/view-runtime/GuardFixture.tsx`, source))).toBe(true);
  });

  it('a local named document passes', () => {
    const source = [
      'interface Doc {\n  readonly data: unknown;\n}\n',
      'export function data(document: Doc): unknown {\n  return document.data;\n}\n',
    ].join('');
    expect(restricted(lint(`${BLOCKS}/guard-fixture.ts`, source))).toBe(false);
  });

  it('a file under src/web passes', () => {
    expect(
      restricted(lint(`${BLOCKS}/web/guard-fixture.ts`, 'export const width = (): number => window.innerWidth;\n')),
    ).toBe(false);
  });

  it('a test file and the testing folder pass', () => {
    const source = 'export const width = (): number => window.innerWidth;\n';
    expect(restricted(lint(`${BLOCKS}/guard-fixture.test.ts`, source))).toBe(false);
    expect(restricted(lint(`${BLOCKS}/testing/guard-fixture.ts`, source))).toBe(false);
  });

  it('a React block outside the view runtime is the web renderer and may use the DOM', () => {
    const source = 'export function Width(): number {\n  return window.innerWidth;\n}\n';
    expect(restricted(lint(`${BLOCKS}/GuardFixture.tsx`, source))).toBe(false);
  });
});
