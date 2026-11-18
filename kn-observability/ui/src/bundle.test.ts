// @vitest-environment node
// The committed bundle (kn-protocol `modules/kn-observability/ui/`) and `records/components.json`
// are this source's build (kn-dev spec p5/17 C22, C26): a fresh build into a scratch directory
// gives the same files, and knModule's check (M9) finds the components records current.
import { mkdtempSync, readdirSync, readFileSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, relative, resolve } from 'node:path';
import { build } from 'vite';
import { afterAll, expect, it } from 'vitest';

const root = resolve(import.meta.dirname, '..');
const committed = resolve(root, '..', '..', 'kn-protocol', 'modules', 'kn-observability', 'ui');
const scratch = mkdtempSync(join(tmpdir(), 'kn-observability-ui-'));
afterAll(() => rmSync(scratch, { recursive: true, force: true }));

function files(dir: string): Record<string, string> {
  const out: Record<string, string> = {};
  const walk = (at: string): void => {
    for (const name of readdirSync(at)) {
      const path = join(at, name);
      if (statSync(path).isDirectory()) {
        walk(path);
      } else {
        out[relative(dir, path)] = readFileSync(path, 'utf8');
      }
    }
  };
  walk(dir);
  return out;
}

it('the committed bundle is a fresh build of this source', { timeout: 60_000 }, async () => {
  // Vitest runs with NODE_ENV `test`, which picks React's development JSX runtime; the
  // committed bundle is a production build.
  const nodeEnv = process.env.NODE_ENV;
  process.env.NODE_ENV = 'production';
  process.env.OBSERVABILITY_UI_OUT = scratch;
  process.env.KN_MODULE_CHECK = '1';
  try {
    await build({ configFile: join(root, 'vite.config.ts'), logLevel: 'silent', mode: 'production' });
  } finally {
    process.env.NODE_ENV = nodeEnv;
    delete process.env.OBSERVABILITY_UI_OUT;
    delete process.env.KN_MODULE_CHECK;
  }
  expect(files(scratch)).toEqual(files(committed));
});
