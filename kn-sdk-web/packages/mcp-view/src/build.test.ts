/** The built view app (kn-dev spec p8/08 R7, R21): the committed files as the build wrote them. */
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { inflateRawSync } from 'node:zlib';
import { describe, expect, it } from 'vitest';

const here = path.dirname(fileURLToPath(import.meta.url));
const read = (name: string) => readFileSync(path.resolve(here, '../built', name), 'utf8');
const html = read('view.html');
const manifest = JSON.parse(read('manifest.json')) as {
  files: Record<string, string>;
  sizes: { rawBytes: number; brotliBytes: number; wasmBase64RawBytes: number };
  budget: { rawBytes: number; brotliBytes: number };
  uiCoreWasm: string;
};
const wasm = readFileSync(path.resolve(here, '../../ui-core/wasm/kn_ui_core_wasm_bg.wasm'));

/** The document's markup outside its inline elements' text. */
const markup = html.replace(/<(script|style)(\b[^>]*)>[\s\S]*?<\/\1>/g, '<$1$2></$1>');
const styles = [...html.matchAll(/<style>([\s\S]*?)<\/style>/g)].map((match) => match[1] ?? '').join('\n');
const scripts = [...html.matchAll(/<script type="module">([\s\S]*?)<\/script>/g)].map((match) => match[1] ?? '');

describe('the built view app', () => {
  it('no external URL, eval, remote import or web font', () => {
    // One module script, inline; the other script elements are data.
    expect(scripts).toHaveLength(1);
    expect([...markup.matchAll(/<script\b([^>]*)>/g)].map((match) => match[1]?.trim())).toEqual([
      'type="application/json" id="kn-client-settings"',
      'type="application/octet-stream" id="kn-ui-core-wasm"',
      'type="application/octet-stream" id="kn-icon-sheet"',
      'type="module"',
    ]);
    // No element of the markup loads anything.
    expect(markup).not.toMatch(/\s(src|href|srcset|action|poster|data)\s*=/i);
    expect(markup).not.toMatch(/<(link|img|iframe|object|embed|base|source|video|audio)\b/i);
    // No style loads anything or names a font file.
    expect(styles).not.toMatch(/@import|@font-face/i);
    expect([...styles.matchAll(/url\(\s*(['"]?)([^'")]*)\1\s*\)/g)].map((match) => match[2])).toEqual(
      expect.not.arrayContaining([expect.not.stringMatching(/^(data:|#)/)]),
    );
    // No code evaluation, and no import of anything: the script is one self-contained module.
    const script = scripts[0] ?? '';
    expect(script).not.toMatch(/\beval\s*\(/);
    expect(script).not.toMatch(/\bnew\s+Function\s*\(|[^.\w]Function\s*\(\s*["'`]/);
    expect(script).not.toMatch(/\bimport\s*\(/);
    expect(script).not.toMatch(/(^|[;}\s])import\s*[\w{*][^;]*\sfrom\s*["'`]/);
    expect(script).not.toMatch(/\bimportScripts\s*\(/);
    // No browser storage.
    expect(script).not.toMatch(/\b(localStorage|sessionStorage|indexedDB)\b/);
    // The WASM is the committed one, inline, deflated (raw).
    const inline = /<script type="application\/octet-stream" id="kn-ui-core-wasm">([^<]*)<\/script>/.exec(html)?.[1];
    expect(inflateRawSync(Buffer.from(inline ?? '', 'base64')).equals(wasm)).toBe(true);
  });

  it('the manifest names the files, the WASM and sizes within the budget', () => {
    expect(manifest.files['view.html']).toBe(createHash('sha256').update(html).digest('hex'));
    expect(manifest.files['catalog.json']).toBe(createHash('sha256').update(read('catalog.json')).digest('hex'));
    expect(manifest.uiCoreWasm).toBe(createHash('sha256').update(wasm).digest('hex'));
    expect(manifest.sizes.rawBytes).toBe(Buffer.byteLength(html));
    expect(manifest.budget).toEqual({ rawBytes: 5 * 1024 * 1024, brotliBytes: Math.round(1.6 * 1024 * 1024) });
    expect(manifest.sizes.rawBytes).toBeLessThanOrEqual(manifest.budget.rawBytes);
    expect(manifest.sizes.brotliBytes).toBeLessThanOrEqual(manifest.budget.brotliBytes);
  });

  it('scans the listed sources only, never its own build', () => {
    // Tailwind's automatic detection would scan `built/view.html` and keep the classes of the
    // previous build, so a build would not be reproducible from source alone.
    const css = readFileSync(path.resolve(here, 'view.css'), 'utf8');
    expect(css).toMatch(/^@import "tailwindcss" source\(none\);$/m);
    const sources = [...css.matchAll(/^@source\s+(?:not\s+)?"([^"]+)";$/gm)].map((match) =>
      path.relative(path.resolve(here, '..'), path.resolve(here, match[1] ?? '')),
    );
    expect(sources.length).toBeGreaterThan(0);
    expect(sources.filter((source) => source === '' || source.startsWith('built'))).toEqual([]);
  });
});
