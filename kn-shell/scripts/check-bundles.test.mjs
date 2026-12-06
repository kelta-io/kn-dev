// `check-bundles.mjs` against a synthetic build: the clean one passes, and each change below fails
// exactly its check (spec p2/09a B1–B6, B8; spec p2/09's B9; spec p3/13's B13; spec p4/16's B4: no
// import map scope). `pnpm run test` runs it with `node --test`.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { appendFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { after, describe, it } from 'node:test';
import {
  catalogKeys,
  checkBundles,
  checkSetupSource,
  chromeIconModules,
  descriptorSentinels,
  packageOfModule,
  R18_PNG_FILE,
  R18_PULL_REQUEST_FILE,
  scripts,
  seededNames,
  withoutComments,
} from './check-bundles.mjs';

const sri = (text) => `sha256-${createHash('sha256').update(text).digest('base64')}`;
const temp = mkdtempSync(join(tmpdir(), 'kn-check-bundles-'));
after(() => rmSync(temp, { recursive: true, force: true }));

let count = 0;

/** The model of a small, clean build; `change` edits it before it is written and hashed. */
function model() {
  return {
    pageCode: 'import { useState } from "react";\nexport const Page = () => typeof useState;\n',
    sharedImports: ['useState'],
    range: '^19.2',
    facadeExports: ['useState'],
    shellModules: ['src/main.tsx', 'node_modules/react/index.js'],
    bundleModules: ['mfe/setup/src/page.ts'],
    extraInline: '',
    importMapFirst: true,
    importMap: null,
    headerHash: null,
    pinned: true,
  };
}

function write(file, content) {
  mkdirSync(dirname(file), { recursive: true });
  writeFileSync(file, content);
}

/** Writes the build of `m` and returns its `dist` and `info` directories. */
function build(m) {
  const base = join(temp, `build-${count++}`);
  const root = join(base, 'root');
  const dist = join(base, 'dist');
  const info = join(base, 'info');

  const page = 'assets/core-page-1.js';
  const manifest = {
    name: 'setup',
    version: '0.2.0',
    shared: { react: { range: m.range, imports: m.sharedImports } },
    exposes: { 'core.page': { kind: 'page', file: page, export: 'Page', imports: [] } },
    files: { [page]: sri(m.pageCode) },
  };
  const manifestText = `${JSON.stringify(manifest, null, 2)}\n`;
  write(join(dist, 'ui/setup', page), m.pageCode);
  write(join(dist, 'ui/setup/ui-manifest.json'), manifestText);
  const integrity = sri(manifestText);

  const facade = 'assets/shared-react-1.js';
  const entry = 'assets/index-1.js';
  write(join(dist, 'ui/shell', facade), 'export { useState } from "./react-1.js";\n');
  write(join(dist, 'ui/shell', entry), `const pin = ${JSON.stringify(m.pinned ? integrity : 'none')};\n`);
  const imports = { react: `/ui/shell/${facade}`, 'react-dom': `/ui/shell/${facade}` };
  const importMap = m.importMap ?? JSON.stringify({ imports });
  const mapScript = `<script type="importmap">${importMap}</script>`;
  const moduleScript = `<script type="module" crossorigin src="/ui/shell/${entry}"></script>`;
  const head = m.importMapFirst ? `${mapScript}${moduleScript}` : `${moduleScript}${mapScript}`;
  write(join(dist, 'ui/shell/index.html'), `<!doctype html><html><head>${head}${m.extraInline}</head></html>\n`);
  write(
    join(dist, 'nginx/kn-script-hashes.conf'),
    `add_header Kn-Script-Hashes "'${m.headerHash ?? sri(importMap)}'" always;\n`,
  );

  const chunk = (name, moduleIds, imports = [], facadeModuleId = null) => ({
    name,
    isEntry: true,
    facadeModuleId,
    imports,
    dynamicImports: [],
    moduleIds: moduleIds.map((id) => join(root, id)),
  });
  write(
    join(info, 'shell.json'),
    JSON.stringify({
      root,
      base: '/ui/shell/',
      importMap,
      bundleMap: {
        bundles: [
          { name: 'setup', manifest: '/ui/setup/ui-manifest.json', integrity, exposes: { 'core.page': 'page' } },
        ],
        shared: {
          react: { version: '19.2.9', exports: m.facadeExports },
          'react-dom': { version: '19.2.9', exports: [] },
        },
      },
      facades: { react: { file: facade, exports: m.facadeExports } },
      chunks: {
        [entry]: chunk('index', m.shellModules, [facade], join(root, 'index.html')),
        [facade]: chunk('shared-react', ['node_modules/react/index.js']),
      },
    }),
  );
  write(
    join(info, 'setup.json'),
    JSON.stringify({ name: 'setup', chunks: { [page]: { moduleIds: m.bundleModules.map((id) => join(root, id)) } } }),
  );
  return { dist, info, setup: join(dist, 'ui/setup') };
}

/** The checks a build fails, by number. */
function failing(m, options = {}) {
  const built = build(m);
  options.after?.(built);
  return [
    ...new Set(checkBundles({ ...built, budget: options.budget }).failures.map((f) => f.slice(0, f.indexOf(':')))),
  ];
}

const changed = (edit) => {
  const m = model();
  edit(m);
  return m;
};

/** Every failure of the build of `edit`, with the descriptor sentinels `sentinels` (B9). */
const fails = (edit, sentinels = []) => checkBundles({ ...build(changed(edit)), sentinels }).failures;

describe('check-bundles', () => {
  it('passes a clean build', () => {
    assert.deepEqual(failing(model()), []);
  });

  it('B1: a module under mfe/ in the shell graph', () => {
    assert.deepEqual(failing(changed((m) => m.shellModules.push('mfe/setup/src/SetupHub.tsx'))), ['B1']);
  });

  it('B2: a bundle bundling a package the shell bundles, or a workspace package', () => {
    assert.deepEqual(failing(changed((m) => m.bundleModules.push('node_modules/react/index.js'))), ['B2']);
    assert.deepEqual(failing(changed((m) => m.bundleModules.push('packages/shell-api/src/index.tsx'))), ['B2']);
  });

  it('B3: a shared name the facade does not export, or a range the shell does not satisfy', () => {
    assert.deepEqual(failing(changed((m) => m.sharedImports.push('useId'))), ['B3']);
    assert.deepEqual(failing(changed((m) => (m.range = '^19.3'))), ['B3']);
  });

  it('B4: a second inline script, a map after the module script, a non-shared mapping, a header off the hash', () => {
    assert.deepEqual(failing(changed((m) => (m.extraInline = '<script>alert(1)</script>'))), ['B4']);
    assert.deepEqual(failing(changed((m) => (m.importMapFirst = false))), ['B4']);
    assert.deepEqual(
      failing(
        changed((m) => (m.importMap = JSON.stringify({ imports: { lodash: '/ui/shell/assets/shared-react-1.js' } }))),
      ),
      ['B4'],
    );
    assert.deepEqual(
      failing(changed((m) => (m.importMap = JSON.stringify({ imports: { react: 'https://cdn.example/react.js' } })))),
      ['B4'],
    );
    assert.deepEqual(failing(changed((m) => (m.headerHash = sri('another map')))), ['B4']);
  });

  it('B4: an import map with any scope (kn-dev spec p4/16 C15: no module scope)', () => {
    const imports = { react: '/ui/shell/assets/shared-react-1.js' };
    assert.deepEqual(
      failing(
        changed((m) => {
          m.importMap = JSON.stringify({ imports, scopes: { '/ui/modules/': imports } });
        }),
      ),
      ['B4'],
    );
  });

  it('B5: an end-user graph over the budget', () => {
    assert.deepEqual(failing(model(), { budget: 10 }), ['B5']);
  });

  // Kn-dev spec p8/14 R7: the chrome set is static; any other icon, or Lucide's map of them all,
  // in the walk would grow the entry with icons a page may never draw.
  it('no per-icon module in the entry chunk', () => {
    const icon = (name) => `node_modules/lucide-react/dist/esm/icons/${name}.mjs`;
    const chromeIcons = chromeIconModules(
      "import {\n  House,\n  KeyRound,\n  type LucideIcon,\n  Building2,\n} from 'lucide-react';\n",
    );
    assert.deepEqual([...chromeIcons].sort(), ['building-2', 'house', 'key-round']);
    const withModules = (...ids) => build(changed((m) => m.shellModules.push(...ids)));
    assert.deepEqual(checkBundles({ ...withModules(icon('house'), icon('key-round')), chromeIcons }).failures, []);
    const extra = checkBundles({ ...withModules(icon('house'), icon('rocket')), chromeIcons }).failures;
    assert.deepEqual(extra, [
      "B5: assets/index-1.js holds the icon module rocket, which is not in @kn/ui's chrome set",
    ]);
    const map = checkBundles({
      ...withModules('node_modules/lucide-react/dist/esm/dynamicIconImports.mjs'),
      chromeIcons,
    }).failures;
    assert.deepEqual(map, ["B5: assets/index-1.js holds lucide-react's dynamicIconImports: it must stay a lazy chunk"]);
  });

  it('B6: a file off its hash, an unlisted file, a manifest the shell does not pin', () => {
    assert.deepEqual(
      failing(model(), { after: ({ setup }) => appendFileSync(join(setup, 'assets/core-page-1.js'), '//') }),
      ['B6'],
    );
    assert.deepEqual(failing(model(), { after: ({ setup }) => write(join(setup, 'assets/extra-1.js'), '') }), ['B6']);
    assert.deepEqual(failing(changed((m) => (m.pinned = false))), ['B6']);
  });

  it('B8: a dynamic import() in bundle code', () => {
    assert.deepEqual(failing(changed((m) => (m.pageCode = 'export const Page = () => import("./other.js");\n'))), [
      'B8',
    ]);
  });

  it('B13: bundle code reading process.env or requiring a module', () => {
    assert.deepEqual(failing(changed((m) => (m.pageCode = 'export const mode = process.env.NODE_ENV;\n'))), ['B13']);
    const shim =
      'throw Error("Calling `require` for react in an environment that doesn\'t expose the `require` function.");';
    assert.deepEqual(failing(changed((m) => (m.pageCode = `export const f = () => { ${shim} };\n`))), ['B13']);
  });

  it('B9: no chunk holds a descriptor', () => {
    const sentinel = 'A sentinel description only a descriptor of the catalog holds.';
    const key = fails((m) => {
      m.pageCode += 'export const d = {key:"kn.x",propsSchema:{type:"object"}};\n';
    });
    assert.ok(
      key.some((f) => f.startsWith('B9:') && f.includes('propsSchema')),
      key.join('\n'),
    );
    const quoted = fails((m) => {
      m.pageCode += 'export const d = JSON.parse(\'{"propsSchema": {}}\');\n';
    });
    assert.ok(
      quoted.some((f) => f.startsWith('B9:')),
      quoted.join('\n'),
    );
    const described = fails(
      (m) => {
        m.pageCode += `export const d = ${JSON.stringify(sentinel)};\n`;
      },
      [sentinel],
    );
    assert.ok(
      described.some((f) => f.startsWith('B9:') && f.includes('description')),
      described.join('\n'),
    );
    // Reading the attribute is not holding one.
    const read = fails((m) => {
      m.pageCode += 'export const p = (a) => (a.propsSchema ? a.propsSchema : {});\n';
    });
    assert.deepEqual(
      read.filter((f) => f.startsWith('B9:')),
      [],
    );
    assert.deepEqual(
      descriptorSentinels({ records: [{ description: sentinel }, { description: 'Short.' }, { description: null }] }),
      [sentinel],
    );
  });

  it('reads packages and scripts', () => {
    assert.equal(packageOfModule('/r/node_modules/.pnpm/react@19.2.0/node_modules/react/index.js'), 'react');
    assert.equal(packageOfModule('/r/node_modules/@kn/ui/dist/index.js'), '@kn/ui');
    assert.equal(packageOfModule('/r/src/main.tsx'), null);
    assert.deepEqual(
      scripts('<script type="importmap">{}</script><script type="module" src="/a.js"></script>').map((s) => [
        s.inline,
        s.type,
      ]),
      [
        [true, 'importmap'],
        [false, 'module'],
      ],
    );
  });
});

describe('setup source checks (kn-dev spec p2/41)', () => {
  const block = (body) => ({
    path: 'mfe/setup/src/blocks/pages/demo/Demo.tsx',
    text: `export function Demo({ props }) {\n  const t = useT();\n  return ${body};\n}\n`,
  });
  const source = (overrides = {}) => ({
    exposes: { 'kn.demo': { kind: 'block', entry: 'src/blocks/index.ts', export: 'demoBlock' } },
    files: [block("<p title={t('core.demo.title')}>{t('core.demo.title')}</p>")],
    messages: { 'core.demo.title': 'Demo' },
    known: new Set(['ui.error.retry']),
    seeded: new Set(['core.setup', 'collections']),
    ...overrides,
  });
  const checks = (overrides) => [...new Set(checkSetupSource(source(overrides)).map((f) => f.split(':')[0]))];

  it('passes clean setup code', () => {
    assert.deepEqual(checkSetupSource(source()), []);
  });

  it('B10: a page in exposes.json', () => {
    assert.deepEqual(
      checks({ exposes: { 'core.setup-hub': { kind: 'page', entry: 'src/SetupHub.tsx', export: 'SetupHub' } } }),
      ['B10'],
    );
  });

  it('B11: a literal a user sees, or a key with no message', () => {
    assert.deepEqual(checks({ files: [block('<Input aria-label="Search" />')] }), ['B11']);
    assert.deepEqual(checks({ files: [block('<Input placeholder="Type here" />')] }), ['B11']);
    assert.deepEqual(checks({ files: [block('<p>Nothing here</p>')] }), ['B11']);
    assert.deepEqual(checks({ files: [block("<p>{'Nothing here'}</p>")] }), ['B11']);
    assert.deepEqual(checks({ files: [block("<p>{t('core.demo.missing')}</p>")] }), ['B11']);
    // The shell's own catalogs count, and a comment is not code.
    assert.deepEqual(checks({ files: [block("<p>{t('ui.error.retry')}</p> // <b>Not text</b>")] }), []);
  });

  it('B12: a seeded route or routed collection name as a literal', () => {
    assert.deepEqual(checks({ files: [block('<RouteLink route="x" params={{ to: \'core.setup\' }} />')] }), ['B12']);
    assert.deepEqual(checks({ files: [block("useRecord('collections', props.id)")] }), ['B12']);
    // The API's own vocabulary lives in api.ts, and a comment may name a route.
    assert.deepEqual(
      checks({ files: [{ path: 'mfe/setup/src/api.ts', text: "export const COLLECTIONS = 'collections';\n" }] }),
      [],
    );
    assert.deepEqual(checks({ files: [block("null /* opens 'core.setup' */")] }), []);
  });

  it('R18: a bound value rendered into href or src', () => {
    assert.deepEqual(checks({ files: [block("<a href={props.url}>{t('core.demo.title')}</a>")] }), ['R18']);
    assert.deepEqual(checks({ files: [block('<img alt="" src={String(props.logo)} />')] }), ['R18']);
    assert.deepEqual(checks({ files: [block("<a href={navigation.href(route)}>{t('core.demo.title')}</a>")] }), []);
  });

  it("R18: pullRequestHref(…) is a link only in the git page's file", () => {
    const link = "<a href={pullRequestHref(push) ?? undefined}>{t('core.demo.title')}</a>";
    assert.deepEqual(checks({ files: [{ ...block(link), path: R18_PULL_REQUEST_FILE }] }), []);
    assert.deepEqual(checks({ files: [block(link)] }), ['R18']);
    assert.deepEqual(
      checks({
        files: [{ ...block('<a href={push.attributes.pullRequestUrl}>x</a>'), path: R18_PULL_REQUEST_FILE }],
      }).filter((check) => check === 'R18'),
      ['R18'],
    );
  });

  it("R18: pngDataUri(…) is an image only in the document preview's file", () => {
    const image = '<img alt="" src={pngDataUri(page.image)} />';
    assert.deepEqual(checks({ files: [{ ...block(image), path: R18_PNG_FILE }] }), []);
    assert.deepEqual(checks({ files: [block(image)] }), ['R18']);
    assert.deepEqual(
      checks({ files: [{ ...block('<img alt="" src={page.image} />'), path: R18_PNG_FILE }] }).filter(
        (check) => check === 'R18',
      ),
      ['R18'],
    );
  });

  it('reads catalogs, seeded names and comments as the checks need', () => {
    assert.deepEqual(catalogKeys("export const m = {\n  'a.b': 'x',\n  'c.d-e': { one: 'y' },\n};\n"), [
      'a.b',
      'c.d-e',
    ]);
    assert.deepEqual(
      [...seededNames({ records: [{ name: 'core.x', target: { params: { routes: [{ collection: 'users' }] } } }] })],
      ['core.x', 'users'],
    );
    assert.equal(withoutComments("a // b\n'http://x' /* c */"), "a     \n'http://x'        ");
  });
});
