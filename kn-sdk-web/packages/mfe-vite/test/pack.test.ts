// @vitest-environment node
// packModule (kn-dev spec p4/08 C22): byte for byte kn-protocol's builder on its modules
// (`test/vectors/`, a symlink to kn-protocol's `modules/`: one directory per module, beside its
// `index.json`), and the digests it fills match the files.
import { execFileSync, spawnSync } from 'node:child_process';
import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs';
import { join, resolve } from 'node:path';
import { afterAll, describe, expect, it } from 'vitest';
import { jcs, packModule, sha256 } from '../src/pack.ts';

const VECTORS = resolve(import.meta.dirname, 'vectors');
const BASE = resolve(import.meta.dirname, '../../../build');
mkdirSync(BASE, { recursive: true });
const scratch = mkdtempSync(join(BASE, 'kn-pack-'));
afterAll(() => rmSync(scratch, { recursive: true, force: true }));

/** For a test that starts a Node process: that alone can take over 5 s on a busy CI runner. */
const SPAWNS = { timeout: 30_000 };

let count = 0;
const fresh = (): string => {
  count += 1;
  return join(scratch, `p${count}`);
};

/** A source directory from a vector: its manifest without the digest, and its package/. */
function sourceOf(vector: string, keepPath: boolean): string {
  const dir = fresh();
  mkdirSync(dir, { recursive: true });
  const manifest = JSON.parse(readFileSync(join(VECTORS, vector, 'kn-module.json'), 'utf8')) as Record<string, unknown>;
  const source = keepPath ? { ...manifest, package: { path: 'kn-package.json' } } : { ...manifest };
  if (!keepPath) {
    delete source.package;
  }
  writeFileSync(join(dir, 'kn-module.src.json'), `${JSON.stringify(source, null, 2)}\n`);
  cpSync(join(VECTORS, vector, 'package'), join(dir, 'package'), { recursive: true });
  return dir;
}

const vectors = readdirSync(VECTORS, { withFileTypes: true })
  .filter((entry) => entry.isDirectory())
  .map((entry) => entry.name)
  .sort();

describe('packModule', () => {
  it('has vectors', () => {
    expect(vectors.length).toBeGreaterThan(0);
  });

  it.each(vectors)("equals kn-protocol's builder byte for byte: %s", (vector) => {
    for (const keepPath of [true, false]) {
      const out = fresh();
      packModule(sourceOf(vector, keepPath), out);
      expect(readFileSync(join(out, 'kn-package.json'))).toEqual(
        readFileSync(join(VECTORS, vector, 'kn-package.json')),
      );
      if (keepPath) {
        expect(readFileSync(join(out, 'kn-module.json'))).toEqual(
          readFileSync(join(VECTORS, vector, 'kn-module.json')),
        );
      }
      const manifest = JSON.parse(readFileSync(join(out, 'kn-module.json'), 'utf8')) as { package: { sha256: string } };
      expect(manifest.package.sha256).toBe(sha256(readFileSync(join(out, 'kn-package.json'))));
    }
  });

  // kn-dev spec p4/16 C2 (f): a module's UI is catalog views, so a source with UI code is refused.
  it('refuses a ui directory', SPAWNS, () => {
    const words =
      "A module's UI is catalog views: ship ui-views, ui-routes, ui-slot-assignments and ui-messages in its package, with no UI code.";
    const dir = sourceOf(vectors[0] ?? '', true);
    mkdirSync(join(dir, 'ui/assets'), { recursive: true });
    writeFileSync(join(dir, 'ui/assets/components-abc.js'), 'export const a = 1;\n');
    const out = fresh();
    expect(() => packModule(dir, out)).toThrow(words);
    expect(existsSync(out)).toBe(false);
    // The CLI says the same and exits 1.
    const cli = spawnSync(process.execPath, [resolve(import.meta.dirname, '../node/pack-cli.js'), dir, fresh()], {
      encoding: 'utf8',
    });
    expect(cli.status).toBe(1);
    expect(cli.stderr).toContain(words);
    // A manifest `ui` member is refused as well, with no ui/ directory.
    rmSync(join(dir, 'ui'), { recursive: true });
    const src = JSON.parse(readFileSync(join(dir, 'kn-module.src.json'), 'utf8')) as Record<string, unknown>;
    writeFileSync(
      join(dir, 'kn-module.src.json'),
      JSON.stringify({ ...src, ui: { manifest: { path: 'ui/ui-manifest.json' } } }),
    );
    expect(() => packModule(dir, fresh())).toThrow(words);
  });

  it('refuses a link, binary content and a used output', () => {
    const dir = sourceOf(vectors[0] ?? '', true);
    symlinkSync('/etc/hostname', join(dir, 'package/link.json'));
    expect(() => packModule(dir, fresh())).toThrow(/not a regular file/);
    rmSync(join(dir, 'package/link.json'));
    writeFileSync(join(dir, 'package/blob.bin'), Buffer.from([0xff, 0xfe, 0x00]));
    expect(() => packModule(dir, fresh())).toThrow(/not UTF-8/);
    rmSync(join(dir, 'package/blob.bin'));
    const used = fresh();
    mkdirSync(used);
    writeFileSync(join(used, 'x'), '');
    expect(() => packModule(dir, used)).toThrow(/not empty/);
  });

  it('jcs sorts member names by UTF-16 code units and writes ES numbers', () => {
    expect(jcs({ b: 1, a: [true, null, 'x'], é: 1.5, A: -0 })).toBe('{"A":0,"a":[true,null,"x"],"b":1,"é":1.5}');
    expect(() => jcs({ n: Number.NaN })).toThrow();
  });

  it('kn-module-pack writes the directory, and exits 2 on usage', SPAWNS, () => {
    const bin = resolve(import.meta.dirname, '../node/pack-cli.js');
    const out = fresh();
    execFileSync(process.execPath, [bin, sourceOf(vectors[0] ?? '', true), out]);
    expect(readFileSync(join(out, 'kn-module.json'))).toEqual(
      readFileSync(join(VECTORS, vectors[0] ?? '', 'kn-module.json')),
    );
    expect(spawnSync(process.execPath, [bin]).status).toBe(2);
    expect(spawnSync(process.execPath, [bin, join(scratch, 'missing'), fresh()]).status).toBe(1);
  });
});
