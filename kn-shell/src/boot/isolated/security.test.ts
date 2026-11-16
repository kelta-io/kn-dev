// The shell's CSP admits the isolated origin as a frame source only (kn-dev spec p4/14 C8): the
// edge's `shell` profile sets `frame-src {isolatedUiOrigin}`, which is `'none'` while isolated UI is
// off. So the shell may frame nothing of its own: the one frame it renders is an isolated module's
// (`IsolatedBlock.tsx`), and it never fetches, preloads or imports from the isolated origin (C11).
import { readdirSync, readFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import { describe, expect, it } from 'vitest';

const ROOT = process.cwd();

function sources(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) {
      return entry.name === 'node_modules' ? [] : sources(path);
    }
    return /\.(tsx?|html)$/.test(entry.name) && !/\.test\.tsx?$/.test(entry.name) ? [path] : [];
  });
}

const FILES = [...sources(join(ROOT, 'src')), ...sources(join(ROOT, 'mfe')), join(ROOT, 'index.html')].map((path) => ({
  path: relative(ROOT, path),
  // Code only: comments may name an element.
  text: readFileSync(path, 'utf8')
    .split('\n')
    .filter((line) => !/^\s*(\/\/|\*|\/\*)/.test(line))
    .join('\n'),
}));

describe('the shell under frame-src', () => {
  it('only the isolated block renders a frame, so frame-src none loses nothing of the shell', () => {
    const framing = FILES.filter(({ text }) =>
      /<iframe\b|createElement\(\s*['"]iframe['"]|<frame\b|<object\b|<embed\b/i.test(text),
    );
    expect(framing.map(({ path }) => path)).toEqual(['src/boot/isolated/IsolatedBlock.tsx']);
  });

  it('the isolated code never fetches, preloads or imports a file', () => {
    const isolated = FILES.filter(
      ({ path }) => path.startsWith('src/boot/isolated/') && path !== 'src/boot/isolated/calls.ts',
    );
    for (const { path, text } of isolated) {
      expect([path, /\bfetch\(|import\(|modulepreload|\bpreload\(/.test(text)]).toEqual([path, false]);
    }
  });
});
