/**
 * Builds the view app (kn-dev spec p8/08 R7, R9, R21): one HTML document with every script and
 * style inline and the UI core's WASM inline, deflated (raw) and base64-encoded as the icon sheet is,
 * the catalog in `Descriptor::from_record`'s shape, and a manifest with both SHA-256s, the source
 * commit and the sizes. The DEFLATE is fflate's, pure JS: `node:zlib`'s output depends on the host
 * (its zlib picks code paths by CPU), so a macOS build would differ from CI's Linux one.
 *
 *   node scripts/build.ts            # writes built/ and kn-protocol/ui/mcp-view/*.json
 *   node scripts/build.ts --check    # rebuilds in memory; fails on a diff or over the budget
 *
 * Kn-dev spec p8/37 C7: kn-mcp runs the same core for `view_open`, so the build also writes what the
 * View's core loads (`core-catalog.json`) and what the committed WASM asks for over the render corpus
 * (`core-requests.json`), which kn-mcp's tests compare with the native core's requests.
 *
 * Over R7's budget the build fails: the budget is re-decided with Craig, never raised here.
 */
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { brotliCompressSync, constants } from 'node:zlib';
import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { deflateSync } from 'fflate';
import { build, type Plugin, type Rolldown } from 'vite';
import initCore, { UiCore } from '../../ui-core/wasm/kn_ui_core_wasm.js';
import { canonicalJson, catalogRecords, coreCatalog } from '../src/catalog.ts';
import { encodeSheet } from '../src/icon-sheet-encode.ts';
import { clientSettingDefaults, type SettingDefinition } from '../src/manifest.ts';

const here = dirname(import.meta.filename);
const pkg = join(here, '..');
const repo = join(pkg, '../../..');
const BUILT = join(pkg, 'built');
const PROTOCOL = join(repo, 'kn-protocol/ui/mcp-view');
const CORPUS = join(repo, 'kn-protocol/ui/conformance/render');
const WASM = join(pkg, '../ui-core/wasm/kn_ui_core_wasm_bg.wasm');

/** R7's budget. */
export const BUDGET = { rawBytes: 5 * 1024 * 1024, brotliBytes: 2 * 1024 * 1024 } as const;

/** The settings catalogs whose `client` defaults the View's manifest carries (R10). */
const SETTING_CATALOGS = [
  'kn-protocol/packages/core/platform/setting-definitions.json',
  'kn-protocol/modules/kn-edge/package/platform/setting-definitions.json',
  'kn-protocol/modules/kn-files/package/platform/setting-definitions.json',
  'kn-protocol/modules/kn-identity/package/platform/setting-definitions.json',
  'kn-protocol/modules/kn-notify/package/platform/setting-definitions.json',
  'kn-protocol/modules/kn-observability/package/platform/setting-definitions.json',
];

export function clientSettings(): Record<string, unknown> {
  return clientSettingDefaults(
    SETTING_CATALOGS.map(
      (path) => JSON.parse(readFileSync(join(repo, path), 'utf8')) as { records: SettingDefinition[] },
    ),
  );
}

/**
 * The wasm-bindgen glue names its `.wasm` beside itself for a host that passes no bytes; the View
 * always passes them, so the reference goes and no asset is emitted or inlined twice.
 */
function noWasmUrl(): Plugin {
  return {
    name: 'kn-mcp-view-no-wasm-url',
    enforce: 'pre',
    transform(code, id) {
      if (!id.endsWith('kn_ui_core_wasm.js')) return null;
      const reference = "new URL('kn_ui_core_wasm_bg.wasm', import.meta.url)";
      if (!code.includes(reference)) throw new Error('the UI core glue no longer names its wasm as expected');
      return { code: code.replace(reference, 'undefined'), map: null };
    },
  };
}

/**
 * `@kn/blocks`' view registry imports every block; the View draws the kept ones only, so every
 * import of it resolves to `src/registry.tsx`, the same table for the kept keys (R9).
 */
export function ownRegistry(): Plugin {
  const blocksRegistry = join(pkg, '../blocks/src/view-runtime/registry.tsx');
  const own = join(pkg, 'src/registry.tsx');
  return {
    name: 'kn-mcp-view-own-registry',
    enforce: 'pre',
    async resolveId(source, importer, options) {
      if (importer === undefined || importer === own || !source.endsWith('registry.tsx')) return null;
      const resolved = await this.resolve(source, importer, { ...options, skipSelf: true });
      return resolved?.id === blocksRegistry ? own : null;
    },
  };
}

/**
 * Kn-dev spec p8/10 R14: a View session is read-only, so no field control is editable and the
 * rich text editor never mounts. Every import of `@kn/blocks`' `RichTextEditor.tsx` resolves to
 * `src/no-rich-text-editor.tsx`, which keeps Lexical out of the one file (R7's budget).
 */
export function noRichTextEditor(): Plugin {
  const editor = join(pkg, '../blocks/src/RichTextEditor.tsx');
  const stub = join(pkg, 'src/no-rich-text-editor.tsx');
  return {
    name: 'kn-mcp-view-no-rich-text-editor',
    enforce: 'pre',
    async resolveId(source, importer, options) {
      if (importer === undefined || importer === stub || !source.endsWith('RichTextEditor.tsx')) return null;
      const resolved = await this.resolve(source, importer, { ...options, skipSelf: true });
      return resolved?.id === editor ? stub : null;
    },
  };
}

/**
 * Kn-dev spec p8/14 R9: `@kn/ui`'s `Icon.tsx` loads each icon's module on first use, which one file
 * cannot hold. Every import of it resolves to `src/icon.tsx`, which draws from the inline sheet.
 */
export function ownIcon(): Plugin {
  const icon = join(pkg, '../ui/src/Icon.tsx');
  const own = join(pkg, 'src/icon.tsx');
  return {
    name: 'kn-mcp-view-own-icon',
    enforce: 'pre',
    async resolveId(source, importer, options) {
      if (importer === undefined || importer === own || !source.endsWith('Icon.tsx')) return null;
      const resolved = await this.resolve(source, importer, { ...options, skipSelf: true });
      return resolved?.id === icon ? own : null;
    },
  };
}

/** The bundled script and style of `src/main.tsx`. */
async function bundle(): Promise<{ script: string; style: string }> {
  const output = (await build({
    configFile: false,
    root: pkg,
    logLevel: 'warn',
    mode: 'production',
    plugins: [noWasmUrl(), ownRegistry(), noRichTextEditor(), ownIcon(), react(), tailwindcss()],
    build: {
      write: false,
      target: 'es2023',
      minify: true,
      cssCodeSplit: false,
      modulePreload: false,
      assetsInlineLimit: 0,
      sourcemap: false,
      rolldownOptions: {
        input: join(pkg, 'src/main.tsx'),
        output: { format: 'es', codeSplitting: false },
      },
    },
  })) as Rolldown.RolldownOutput | Rolldown.RolldownOutput[];
  const outputs = (Array.isArray(output) ? output : [output]).flatMap((item) => item.output);
  const chunks = outputs.filter((item): item is Rolldown.OutputChunk => item.type === 'chunk');
  const assets = outputs.filter((item): item is Rolldown.OutputAsset => item.type === 'asset');
  if (chunks.length !== 1) throw new Error(`expected one script, got ${chunks.map((chunk) => chunk.fileName)}`);
  const styles = assets.filter((asset) => asset.fileName.endsWith('.css'));
  const others = assets.filter((asset) => !asset.fileName.endsWith('.css'));
  // An asset is emitted for every `new URL(…, import.meta.url)` the graph holds (the formula
  // engine's WASM, behind an editor the View never draws); none may be named by the script.
  const script = (chunks[0] as Rolldown.OutputChunk).code;
  const named = others.filter((asset) => script.includes(asset.fileName.replace(/^assets\//, '')));
  if (named.length > 0) throw new Error(`the script names assets: ${named.map((asset) => asset.fileName)}`);
  return {
    script,
    style: styles.map((asset) => String(asset.source)).join('\n'),
  };
}

/** `</script` or `</style` inside inline text would end the element early. */
function inline(text: string, element: 'script' | 'style'): string {
  const closing = new RegExp(`</${element}`, 'gi');
  return element === 'script' ? text.replace(closing, '<\\/script') : text.replace(closing, '<\\/style');
}

/** The document: inline style, the data elements, then the module script. */
export function documentOf(parts: {
  readonly script: string;
  readonly style: string;
  readonly wasmBase64: string;
  readonly iconSheet: string;
  readonly settings: Readonly<Record<string, unknown>>;
}): string {
  return [
    '<!doctype html>',
    '<html lang="en">',
    '<head>',
    '<meta charset="utf-8">',
    '<meta name="viewport" content="width=device-width, initial-scale=1">',
    '<title>Kelta view</title>',
    `<style>${inline(parts.style, 'style')}</style>`,
    '</head>',
    '<body>',
    '<div id="kn-view"></div>',
    `<script type="application/json" id="kn-client-settings">${inline(JSON.stringify(parts.settings), 'script')}</script>`,
    `<script type="application/octet-stream" id="kn-ui-core-wasm">${parts.wasmBase64}</script>`,
    `<script type="application/octet-stream" id="kn-icon-sheet">${parts.iconSheet}</script>`,
    `<script type="module">${inline(parts.script, 'script')}</script>`,
    '</body>',
    '</html>',
    '',
  ].join('\n');
}

interface Fixture {
  readonly catalog: unknown;
  readonly manifest: unknown;
  readonly context: unknown;
  readonly steps: readonly { readonly now?: string; readonly input: unknown }[];
}

/** Each corpus fixture's `GET`s, `[path, query]` by step, as the committed WASM asks for them. */
export async function coreRequests(): Promise<Record<string, unknown>> {
  await initCore({ module_or_path: readFileSync(WASM) });
  const requests: Record<string, unknown> = {};
  const names = readdirSync(CORPUS, { recursive: true, encoding: 'utf8' }).filter((name) => name.endsWith('.json'));
  for (const name of names.sort()) {
    const fixture = JSON.parse(readFileSync(join(CORPUS, name), 'utf8')) as Fixture;
    const core = new UiCore(
      JSON.stringify(fixture.catalog),
      JSON.stringify(fixture.manifest),
      JSON.stringify(fixture.context),
    );
    requests[name] = fixture.steps.map((step) =>
      (
        JSON.parse(core.handle(JSON.stringify(step.input), step.now)) as {
          effects: { kind: string; method?: string; path?: string; query?: unknown }[];
        }
      ).effects
        .filter((effect) => effect.kind === 'http' && effect.method === 'GET')
        .map(({ path, query }) => [path, query]),
    );
    core.free();
  }
  return requests;
}

function sha256(text: string | Buffer): string {
  return createHash('sha256').update(text).digest('hex');
}

function brotli(text: string | Buffer): number {
  return brotliCompressSync(text, {
    params: { [constants.BROTLI_PARAM_QUALITY]: 11, [constants.BROTLI_PARAM_SIZE_HINT]: Buffer.byteLength(text) },
  }).length;
}

function sourceCommit(): string {
  try {
    return execFileSync('git', ['rev-parse', 'HEAD'], { cwd: repo, encoding: 'utf8' }).trim();
  } catch {
    return 'unknown';
  }
}

export interface Built {
  readonly html: string;
  readonly catalog: string;
  /** `core-catalog.json`: the compiled entries and the client settings the View's core loads. */
  readonly coreCatalog: string;
  /** `core-requests.json`. */
  readonly coreRequests: string;
  readonly manifest: Record<string, unknown>;
}

/** The whole build, in memory. */
export async function buildAll(): Promise<Built> {
  const wasm = readFileSync(WASM);
  // Deflated, as the icon sheet: kn-dev spec p8/15 grew the core past R7's raw budget as base64;
  // the View inflates it with DecompressionStream before the core starts (`main.tsx`).
  const wasmBase64 = Buffer.from(deflateSync(wasm, { level: 9 })).toString('base64');
  const { script, style } = await bundle();
  const iconSheet = encodeSheet();
  const html = documentOf({ script, style, wasmBase64, iconSheet, settings: clientSettings() });
  const catalog = canonicalJson(catalogRecords());
  const manifest = {
    sourceCommit: sourceCommit(),
    files: { 'view.html': sha256(html), 'catalog.json': sha256(catalog) },
    sizes: {
      rawBytes: Buffer.byteLength(html),
      brotliBytes: brotli(html),
      wasmBase64RawBytes: wasmBase64.length,
      wasmBase64BrotliBytes: brotli(wasmBase64),
      iconSheetRawBytes: iconSheet.length,
      scriptRawBytes: Buffer.byteLength(script),
      styleRawBytes: Buffer.byteLength(style),
    },
    budget: BUDGET,
    uiCoreWasm: sha256(wasm),
  };
  return {
    html,
    catalog,
    coreCatalog: canonicalJson({ catalog: coreCatalog(), settings: clientSettings() }),
    coreRequests: canonicalJson(await coreRequests()),
    manifest,
  };
}

/** The budget problems of a build, none when it fits. */
export function budgetProblems(manifest: Built['manifest']): string[] {
  const sizes = manifest.sizes as { rawBytes: number; brotliBytes: number };
  const problems: string[] = [];
  if (sizes.rawBytes > BUDGET.rawBytes)
    problems.push(`view.html is ${sizes.rawBytes} bytes raw, over ${BUDGET.rawBytes}`);
  if (sizes.brotliBytes > BUDGET.brotliBytes) {
    problems.push(`view.html is ${sizes.brotliBytes} bytes brotli, over ${BUDGET.brotliBytes}`);
  }
  return problems;
}

/** The files kn-protocol holds of a build, by name. */
function protocolFiles(built: Built): [string, string][] {
  return [
    ['catalog.json', built.catalog],
    ['core-catalog.json', built.coreCatalog],
    ['core-requests.json', built.coreRequests],
  ];
}

/** The manifest without the commit it was built at: what a check compares. */
function comparable(manifest: Record<string, unknown>): string {
  const { sourceCommit: _, ...rest } = manifest;
  return canonicalJson(rest);
}

function read(path: string): string | null {
  try {
    return readFileSync(path, 'utf8');
  } catch {
    return null;
  }
}

if (process.argv[1] === import.meta.filename) {
  const check = process.argv.includes('--check');
  const built = await buildAll();
  const problems = budgetProblems(built.manifest);
  const sizes = built.manifest.sizes as Record<string, number>;
  console.log(`view.html: ${sizes.rawBytes} bytes raw, ${sizes.brotliBytes} brotli (q11)`);
  if (check) {
    const committed = read(join(BUILT, 'manifest.json'));
    const stale = [
      read(join(BUILT, 'view.html')) !== built.html ? 'built/view.html' : null,
      read(join(BUILT, 'catalog.json')) !== built.catalog ? 'built/catalog.json' : null,
      ...protocolFiles(built).map(([name, text]) =>
        read(join(PROTOCOL, name)) === text ? null : `kn-protocol/ui/mcp-view/${name}`,
      ),
      committed === null || comparable(JSON.parse(committed)) !== comparable(built.manifest)
        ? 'built/manifest.json'
        : null,
    ].filter((name) => name !== null);
    for (const name of stale) console.error(`${name} is stale: run \`pnpm --filter @kn/mcp-view build\` and commit it`);
    if (process.env.KN_MCP_VIEW_OUT !== undefined && stale.length > 0) {
      // CI's artifact to commit.
      const out = process.env.KN_MCP_VIEW_OUT;
      mkdirSync(out, { recursive: true });
      writeFileSync(join(out, 'view.html'), built.html);
      for (const [name, text] of protocolFiles(built)) writeFileSync(join(out, name), text);
      writeFileSync(join(out, 'manifest.json'), canonicalJson(built.manifest));
    }
    if (stale.length > 0) process.exitCode = 1;
  } else {
    mkdirSync(BUILT, { recursive: true });
    mkdirSync(PROTOCOL, { recursive: true });
    writeFileSync(join(BUILT, 'view.html'), built.html);
    writeFileSync(join(BUILT, 'catalog.json'), built.catalog);
    writeFileSync(join(BUILT, 'manifest.json'), canonicalJson(built.manifest));
    for (const [name, text] of protocolFiles(built)) writeFileSync(join(PROTOCOL, name), text);
    console.log('wrote built/ and kn-protocol/ui/mcp-view/');
  }
  for (const problem of problems) console.error(`over R7's budget: ${problem}`);
  if (problems.length > 0) process.exitCode = 1;
}
