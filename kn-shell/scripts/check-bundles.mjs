// The build checks of the shell and its bundles (spec p2/09a → Build, CI and release; B1–B8, B7 is
// Biome's; B4's module scope, B15 and B16 are kn-dev spec p4/08's (C11, Annex F); B9 is kn-dev spec p2/09's S3; B13 is kn-dev spec p3/13 D26; B10–B12 and R18 are kn-dev spec p2/41's source checks of
// the setup bundle, `checkSetupSource`). `pnpm run build` runs it after both builds, on `dist/` and the graphs the builds wrote
// to `.kn-build/`; `scripts/check-bundles.test.mjs` gives each check a failing fixture.
//
//   node scripts/check-bundles.mjs [dist] [.kn-build] [catalog/components.json]
import { createHash } from 'node:crypto';
import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { sharedImports } from '@kn/mfe-vite';
import { manifestProblem, satisfies } from '../src/boot/bundles.ts';

/**
 * The end-user walk's JavaScript budget, uncompressed bytes (D9): v0.1.3's 692,189 plus 4%. A
 * slice that adds end-user code may raise it in the same PR to its measured figure plus 4%, and
 * says why; kn-dev `acceptance/ui/support/setup-mfe.ts` holds the same number. Spec p2/01 raised
 * it to 721,065 plus 4%: the user menu's API tokens entry (its query when self-service is off) and
 * the `shell.api-tokens` route; the page and its messages are a lazy chunk outside the walk. Spec
 * p2/29 raised it to 756,464 plus 4%: the view watch on the tab's one socket (`realtime/client.ts`,
 * `viewFrames.ts`, `provider.tsx`), the `view` route target, and `RecordForm`'s controls and the
 * `blocks.view.*` messages from `@kn/blocks`; the runtime and `shell.view` are a lazy chunk outside
 * the walk. Spec p2/35 raised it to 787,741 plus 4%: sharing the view runtime with the setup
 * bundle splits it from `ViewPage`, which moves code between chunks; the builder itself is setup code.
 * Spec p2/23 raised it to 819,343 plus 4%: the theme provider (the manifest's theme, the user's
 * mode and density from `/api/me/settings`, and their writes), the first-paint cache read in
 * `main.tsx`, and the user menu's mode and density choices and the brand logo. Spec p2/28 raised it
 * to 866,693 plus 4%: `kn.record-list` 1.4.0's saved views and list modes from `@kn/blocks` (the
 * view selector, the filter builder, the column chooser, the mode picker and the board, calendar
 * and gallery renderers), which the `kn.record-list` page's chunk carries. Spec p3/12 raised it to
 * 919,753 plus 4%: `@kn/blocks` 0.5.0 alone measured 909,164 (the record page's approval badge and
 * timeline parts, the lists' `rowParams` and user filters, the realtime hold and the flow
 * adapter's export); the shell adds the menu count badges (`chrome/MenuCount.tsx`), the refetch bound
 * (`shell/refetch.ts`), the realtime frame listeners in `provider.tsx`, the approval actions'
 * `visible` and the record page's approval events, and boot's read of the app copy. The approval
 * dialog is a lazy chunk outside the walk.
 */
// Hierarchy navigation and record view controls measured 962,776 bytes; the optional directory and PDF renderers load on demand.
// Kn-dev spec p2/43 raised it to its measured 1,008,006 plus 4%: the view contracts of `kn.chart`, `kn.stat` and
// `kn.date-range-input` in `compiled.json`, their `blocks.*` messages and `@kn/ui`'s chart palette; the blocks
// themselves are view-runtime code outside the walk.
export const END_USER_JS_BUDGET = 1_048_326;

/**
 * The module facades' JavaScript budget, uncompressed bytes (kn-dev spec p4/08 B16): the module
 * facades and the refusal stub, with the chunks only they reach, as measured in the slice's PR
 * (24,372 bytes, kn-sdk-web a1b4dd9) plus 4%, spec p2/09a D9's rule. A surface change that adds
 * bytes raises it the same way.
 */
export const MODULE_FACADE_JS_BUDGET = 25_347;

/** The import map's one scope (kn-dev spec p4/08 C11). */
const MODULE_SCOPE = '/ui/modules/';

/**
 * Facades no end-user page imports: the view runtime's is reached only by the setup bundle, on a
 * setup route, so it stays with the lazy runtime chunk outside the walk (spec p2/35 R22).
 */
const SETUP_ONLY_FACADES = new Set(['@kn/blocks/view-runtime']);

/** The lazy pages of the end-user walk: `shell.app-home` and the `kn.record-*` blocks. */
export const END_USER_PAGES = ['src/pages/AppHome.tsx', 'src/pages/blocks.tsx'];

/**
 * A descriptor in a chunk: `propsSchema` as an object key, quoted or not (S3). Reading the
 * attribute (`a.propsSchema`, even before a ternary's `:`) is not one.
 */
const DESCRIPTOR_KEY = /[{,]\s*["']?propsSchema["']?\s*:/;
/** Descriptions shorter than this may be ordinary UI text; longer ones belong to a descriptor. */
const DESCRIPTION_SENTINEL_LENGTH = 40;

/** The descriptions of `catalog` (a `components` record file) that only a descriptor holds. */
export function descriptorSentinels(catalog) {
  return (catalog?.records ?? [])
    .map((entry) => entry.description)
    .filter((text) => typeof text === 'string' && text.length >= DESCRIPTION_SENTINEL_LENGTH);
}

const sri = (bytes) => `sha256-${createHash('sha256').update(bytes).digest('base64')}`;
const readJson = (file) => JSON.parse(readFileSync(file, 'utf8'));
const posix = (path) => path.split(sep).join('/');

/** A module id's package when it is under `node_modules`, else null. */
export function packageOfModule(id) {
  const match = /node_modules\/((?:@[^/]+\/)?[^/]+)\//.exec(
    posix(id).replace(/^.*\/node_modules\/\.pnpm\/[^/]+\//, '/'),
  );
  return match === null ? null : match[1];
}

/** Every file under `dir`, relative to it. */
function files(dir, base = dir) {
  if (!existsSync(dir)) {
    return [];
  }
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    return statSync(path).isDirectory() ? files(path, base) : [posix(relative(base, path))];
  });
}

/** The script elements of `html`: inline or not, their type, their position. */
export function scripts(html) {
  return [...html.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/gi)].map((match) => {
    const attrs = match[1] ?? '';
    return {
      index: match.index ?? 0,
      inline: !/\bsrc\s*=/.test(attrs),
      type: /\btype\s*=\s*"([^"]*)"/.exec(attrs)?.[1] ?? '',
      text: match[2] ?? '',
    };
  });
}

/**
 * Runs every check on a build and returns the failures, each `B<n>: …`.
 *
 * - `dist`: `ui/shell/` (index.html, assets/), `ui/<bundle>/` (ui-manifest.json, assets/) and
 *   `nginx/kn-script-hashes.conf`;
 * - `info`: `shell.json` (`knShellHost`) and `<bundle>.json` (`knMfe`).
 */
export function checkBundles({
  dist,
  info,
  budget = END_USER_JS_BUDGET,
  moduleBudget = MODULE_FACADE_JS_BUDGET,
  sentinels = [],
}) {
  const failures = [];
  const fail = (check, message) => failures.push(`${check}: ${message}`);
  const shell = readJson(join(info, 'shell.json'));
  const root = shell.root;
  const shellDir = join(dist, 'ui', 'shell');
  const chunks = shell.chunks;
  const shared = shell.bundleMap.shared;

  // B1: no module under mfe/ is in the shell's output graph, entry and lazy chunks alike.
  for (const [file, chunk] of Object.entries(chunks)) {
    for (const id of chunk.moduleIds) {
      if (posix(relative(root, id)).startsWith('mfe/')) {
        fail('B1', `${file} holds ${posix(relative(root, id))}: setup code reaches the shell's graph`);
      }
    }
  }

  const shellPackages = new Set(
    Object.values(chunks)
      .flatMap((chunk) => chunk.moduleIds)
      .map(packageOfModule)
      .filter((name) => name !== null),
  );

  for (const bundle of shell.bundleMap.bundles) {
    const dir = join(dist, 'ui', bundle.name);
    const manifestFile = join(dir, 'ui-manifest.json');
    if (!existsSync(manifestFile)) {
      fail('B6', `${bundle.name}: no ui-manifest.json`);
      continue;
    }
    const bytes = readFileSync(manifestFile);
    const manifest = JSON.parse(bytes.toString('utf8'));
    const bundleInfo = readJson(join(info, `${bundle.name}.json`));

    // B2: never bundled twice: no module of a package the shell bundles is in a bundle chunk.
    for (const [file, chunk] of Object.entries(bundleInfo.chunks)) {
      for (const id of chunk.moduleIds) {
        const owner = packageOfModule(id);
        const workspace = posix(relative(root, id)).startsWith('packages/');
        if ((owner !== null && shellPackages.has(owner)) || workspace) {
          fail(
            'B2',
            `${bundle.name}/${file} bundles ${owner ?? posix(relative(root, id))}: take it from the shared list`,
          );
        }
      }
    }

    // B3: every shared import is a facade export, and every range holds the shell's version.
    for (const [spec, need] of Object.entries(manifest.shared ?? {})) {
      const have = shared[spec];
      if (have === undefined) {
        fail('B3', `${bundle.name} imports ${spec}, which is not on the shared list`);
        continue;
      }
      const facade = shell.facades[spec];
      for (const name of need.imports) {
        if (!(facade?.exports ?? []).includes(name)) {
          fail('B3', `${bundle.name} imports ${name} from ${spec}, which its facade does not export`);
        }
      }
      if (!satisfies(have.version, need.range)) {
        fail('B3', `${bundle.name} needs ${spec} ${need.range}; the shell bundles ${have.version}`);
      }
    }

    // B6: the manifest's schema, every file's hash, every file listed, and the shell's pin.
    const problem = manifestProblem(manifest);
    if (problem !== null) {
      fail('B6', `${bundle.name}/ui-manifest.json: ${problem}`);
    }
    for (const [file, hash] of Object.entries(manifest.files ?? {})) {
      const path = join(dir, file);
      if (!existsSync(path)) {
        fail('B6', `${bundle.name}/${file} is listed but missing`);
      } else if (sri(readFileSync(path)) !== hash) {
        fail('B6', `${bundle.name}/${file} does not match its hash`);
      }
    }
    for (const file of files(join(dir, 'assets')).map((name) => `assets/${name}`)) {
      if (!file.endsWith('.gz') && !Object.hasOwn(manifest.files ?? {}, file)) {
        fail('B6', `${bundle.name}/${file} is not listed in the manifest`);
      }
    }
    if (bundle.integrity !== sri(bytes)) {
      fail('B6', `the shell pins ${bundle.name}'s manifest at ${bundle.integrity}, not ${sri(bytes)}`);
    }
    const kinds = Object.fromEntries(Object.entries(manifest.exposes ?? {}).map(([key, expose]) => [key, expose.kind]));
    if (JSON.stringify(Object.entries(kinds).sort()) !== JSON.stringify(Object.entries(bundle.exposes).sort())) {
      fail('B6', `the shell's bundle map does not expose what ${bundle.name}'s manifest does`);
    }
    const pinned = Object.keys(chunks).some((file) =>
      readFileSync(join(shellDir, file), 'utf8').includes(bundle.integrity),
    );
    if (!pinned) {
      fail('B6', `no shell chunk holds ${bundle.name}'s manifest hash`);
    }

    // B8: bundle code holds no dynamic import().
    for (const file of Object.keys(manifest.files ?? {})) {
      const path = join(dir, file);
      if (existsSync(path)) {
        for (const message of sharedImports(readFileSync(path, 'utf8'), new Set()).problems) {
          fail('B8', `${bundle.name}/${file}: ${message}`);
        }
      }
    }

    // B13: bundle code needs nothing only Node gives. A library build leaves
    // `process.env.NODE_ENV` as written, and a CommonJS `require` of a shared package becomes
    // rolldown's throwing `require` shim: the module throws when it loads (kn-dev spec p3/13 D26).
    // The bundle's build defines the one and imports the other.
    for (const file of Object.keys(manifest.files ?? {})) {
      const path = join(dir, file);
      if (!existsSync(path)) {
        continue;
      }
      const code = readFileSync(path, 'utf8');
      if (/\bprocess\.env\b/.test(code)) {
        fail('B13', `${bundle.name}/${file}: reads process.env, which no browser defines`);
      }
      if (code.includes("doesn't expose the `require` function")) {
        fail('B13', `${bundle.name}/${file}: requires a module, which no browser can`);
      }
    }
  }

  // B4: one inline script, the import map, before the first module script, mapping only shared
  // specifiers to shell assets; its hash is the nginx include's.
  const html = readFileSync(join(shellDir, 'index.html'), 'utf8');
  const all = scripts(html);
  const inline = all.filter((script) => script.inline);
  const firstModule = all.find((script) => !script.inline && script.type === 'module');
  if (inline.length !== 1 || inline[0].type !== 'importmap') {
    fail('B4', `index.html has ${inline.length} inline script(s); exactly one, the import map, is allowed`);
  } else {
    const [map] = inline;
    if (firstModule === undefined || map.index > firstModule.index) {
      fail('B4', 'the import map is not before the first module script');
    }
    let imports = {};
    let scopes = {};
    try {
      const parsed = JSON.parse(map.text);
      imports = parsed.imports ?? {};
      scopes = parsed.scopes ?? {};
    } catch {
      fail('B4', 'the import map is not JSON');
    }
    // The module scope (kn-dev spec p4/08 C11): exactly `/ui/modules/`; every top-level specifier in
    // it, to its module facade when it is on the module surface and to the refusal stub otherwise.
    const surfaceSpecs = Object.keys(shell.moduleSurface?.specifiers ?? {});
    const scopeKeys = Object.keys(scopes);
    if (scopeKeys.length !== 1 || scopeKeys[0] !== MODULE_SCOPE) {
      fail('B4', `the import map's scopes are ${JSON.stringify(scopeKeys)}; exactly ${MODULE_SCOPE} is allowed`);
    }
    const scope = scopes[MODULE_SCOPE] ?? {};
    const assetUrl = (url) => `${shell.base}${url ?? ''}`;
    for (const [spec, url] of Object.entries(scope)) {
      if (
        typeof url !== 'string' ||
        !url.startsWith(`${shell.base}assets/`) ||
        !existsSync(join(shellDir, url.slice(shell.base.length)))
      ) {
        fail('B4', `the module scope maps ${spec} to ${String(url)}, which is not a shell asset`);
      }
    }
    for (const spec of new Set([...Object.keys(imports), ...surfaceSpecs])) {
      const want = surfaceSpecs.includes(spec)
        ? assetUrl(shell.moduleFacades?.[spec]?.file)
        : assetUrl(shell.moduleRefused);
      if (!Object.hasOwn(scope, spec)) {
        fail('B4', `the module scope does not map ${spec}`);
      } else if (scope[spec] !== want) {
        fail(
          'B4',
          `the module scope maps ${spec} to ${scope[spec]}, not its ${surfaceSpecs.includes(spec) ? 'module facade' : 'refusal stub'}`,
        );
      }
    }
    for (const [spec, url] of Object.entries(imports)) {
      if (!Object.hasOwn(shared, spec)) {
        fail('B4', `the import map maps ${spec}, which is not on the shared list`);
      }
      const prefix = `${shell.base}assets/`;
      if (
        typeof url !== 'string' ||
        !url.startsWith(prefix) ||
        !existsSync(join(shellDir, url.slice(shell.base.length)))
      ) {
        fail('B4', `the import map maps ${spec} to ${String(url)}, which is not a shell asset`);
      }
    }
    const include = join(dist, 'nginx', 'kn-script-hashes.conf');
    const header = existsSync(include)
      ? /Kn-Script-Hashes "'([^']+)'"/.exec(readFileSync(include, 'utf8'))?.[1]
      : undefined;
    if (header !== sri(map.text)) {
      fail('B4', `the nginx include sends ${String(header)}; the import map's hash is ${sri(map.text)}`);
    }
  }

  // B15 (kn-dev spec p4/08 C11): each module facade exports exactly the module surface's names for
  // its specifier. The build fails before this if the shell's installed package lacks one of them.
  for (const [spec, entry] of Object.entries(shell.moduleSurface?.specifiers ?? {})) {
    const facade = shell.moduleFacades?.[spec];
    if (facade?.file === undefined || chunks[facade.file] === undefined) {
      fail('B15', `no module facade for ${spec}`);
      continue;
    }
    const want = [...entry.exports].sort();
    if (JSON.stringify(facade.exports) !== JSON.stringify(want)) {
      fail(
        'B15',
        `the module facade of ${spec} exports ${facade.exports.join(', ')}; the surface lists ${want.join(', ')}`,
      );
    }
  }

  // B16: the module facades' bytes, their entries and the chunks only they reach.
  const moduleBytes = moduleFacadeBytes(shell, chunks, shellDir);
  if (moduleBytes > moduleBudget) {
    fail('B16', `the module facades are ${moduleBytes} bytes of JavaScript; the budget is ${moduleBudget}`);
  }

  // B9 (spec p2/09 S3, C7): no chunk of the shell or of a bundle holds a descriptor: neither
  // `propsSchema` as an object key nor a catalog entry's description. The catalog page reads them
  // from GET /api/components.
  const scriptFiles = [
    ...files(join(shellDir, 'assets')).map((file) => join(shellDir, 'assets', file)),
    ...shell.bundleMap.bundles.flatMap((bundle) =>
      files(join(dist, 'ui', bundle.name, 'assets')).map((file) => join(dist, 'ui', bundle.name, 'assets', file)),
    ),
  ].filter((file) => file.endsWith('.js'));
  for (const file of scriptFiles) {
    const text = readFileSync(file, 'utf8');
    const where = posix(relative(dist, file));
    if (DESCRIPTOR_KEY.test(text)) {
      fail('B9', `${where} holds a descriptor (a propsSchema key)`);
    }
    for (const sentinel of sentinels) {
      if (text.includes(sentinel)) {
        fail('B9', `${where} holds a descriptor's description: ${sentinel.slice(0, 40)}…`);
      }
    }
  }

  // B5: the end-user graph: the entry's static closure, the end-user pages' lazy chunks and their
  // closures, and the facades.
  const walk = (file, seen) => {
    if (seen.has(file) || chunks[file] === undefined) {
      return;
    }
    seen.add(file);
    for (const dep of chunks[file].imports) {
      walk(dep, seen);
    }
  };
  const graph = new Set();
  for (const [file, chunk] of Object.entries(chunks)) {
    const page = chunk.facadeModuleId === null ? null : posix(relative(root, chunk.facadeModuleId));
    if ((chunk.isEntry && chunk.name === 'index') || END_USER_PAGES.includes(page)) {
      walk(file, graph);
    }
  }
  for (const [specifier, facade] of Object.entries(shell.facades)) {
    if (facade.file !== undefined && !SETUP_ONLY_FACADES.has(specifier)) {
      walk(facade.file, graph);
    }
  }
  const bytes = [...graph].reduce((sum, file) => sum + statSync(join(shellDir, file)).size, 0);
  if (bytes > budget) {
    fail('B5', `the end-user graph is ${bytes} bytes of JavaScript; the budget is ${budget}`);
  }
  return { failures, endUserBytes: bytes, moduleBytes };
}

/**
 * The module facades' bytes (B16): the module facade entries and the refusal stub, plus every chunk
 * they reach that no other entry reaches, statically or by a dynamic import.
 */
export function moduleFacadeBytes(shell, chunks, shellDir) {
  const own = new Set(
    [...Object.values(shell.moduleFacades ?? {}).map((facade) => facade.file), shell.moduleRefused].filter(
      (file) => file !== undefined,
    ),
  );
  const reach = (roots, dynamic) => {
    const seen = new Set();
    const visit = (file) => {
      if (seen.has(file) || chunks[file] === undefined) {
        return;
      }
      seen.add(file);
      for (const dep of [...chunks[file].imports, ...(dynamic ? chunks[file].dynamicImports : [])]) {
        visit(dep);
      }
    };
    roots.forEach(visit);
    return seen;
  };
  const others = reach(
    Object.entries(chunks)
      .filter(([file, chunk]) => chunk.isEntry && !own.has(file))
      .map(([file]) => file),
    true,
  );
  return [...reach([...own], false)]
    .filter((file) => !others.has(file))
    .reduce((sum, file) => sum + statSync(join(shellDir, file)).size, 0);
}

/** The one setup file that may name system resource types: the API's own vocabulary (B12). */
const B12_ALLOWED = 'mfe/setup/src/api.ts';

/** The one setup file whose links may be `pullRequestHref(…)`: the git page's pull request links (R18). */
export const R18_PULL_REQUEST_FILE = 'mfe/setup/src/blocks/config/ConfigGit.tsx';

/** The one setup file whose images may be `pngDataUri(…)`: the document preview's pages (R18). */
export const R18_PNG_FILE = 'mfe/setup/src/blocks/documents/Preview.tsx';

/** `text` without comments, keeping line breaks and string literals (a URL's `//` stays). */
export function withoutComments(text) {
  return text.replace(/\/\*[\s\S]*?\*\/|(["'`])(?:\\.|(?!\1)[^\\\n])*\1|\/\/[^\n]*/g, (match, quote) =>
    quote === undefined ? match.replace(/[^\n]/g, ' ') : match,
  );
}

/** Every message key a catalog source declares: `'key': …` at the start of a line. */
export function catalogKeys(text) {
  return [...text.matchAll(/^\s*'([a-z][\w.-]*)'\s*:/gm)].map((match) => match[1]);
}

/** The route names and the routed collection names of a seeded `ui-routes` record file (B12). */
export function seededNames(routes) {
  const names = new Set();
  const visit = (value) => {
    if (Array.isArray(value)) {
      value.forEach(visit);
    } else if (value !== null && typeof value === 'object') {
      for (const [key, inner] of Object.entries(value)) {
        if (key === 'collection' && typeof inner === 'string') names.add(inner);
        visit(inner);
      }
    }
  };
  for (const row of routes.records ?? []) {
    names.add(row.name);
    visit(row.target?.params ?? {});
  }
  return names;
}

const USER_TEXT_ATTRIBUTE = /\s(aria-label|title|placeholder|alt)=(["'])([^"']*[A-Za-z][^"']*)\2/g;
const JSX_TEXT = />\s*([A-Za-z][A-Za-z0-9 ,.!?'’:;-]*?)\s*<\//g;
const JSX_STRING = /[>}]\s*\{\s*(["'])([^"']*[A-Za-z][^"']*)\1\s*\}/g;
const URL_ATTRIBUTE = /\s(href|src)=\{([^}]*)\}/g;

/**
 * The setup bundle's source checks (kn-dev spec p2/41): `exposes` is `mfe/setup/exposes.json`,
 * `files` each non-test source file of `mfe/setup/src` (`{path, text}`, the path from the repo
 * root), `messages` the bundle's `en.json`, `known` every key the shell's catalogs give, and
 * `seeded` the seeded route and routed collection names.
 */
export function checkSetupSource({ exposes, files: sources, messages, known = new Set(), seeded = new Set() }) {
  const failures = [];
  const fail = (check, message) => failures.push(`${check}: ${message}`);
  // B10: a setup screen is a view of blocks: the bundle exposes no page.
  for (const [key, expose] of Object.entries(exposes)) {
    if (expose.kind === 'page') {
      fail('B10', `${key} is exposed as a page; a setup screen is a view of blocks`);
    }
  }
  const own = new Set(Object.keys(messages));
  for (const { path, text: raw } of sources) {
    const text = withoutComments(raw);
    const at = (index) => `${path}:${text.slice(0, index).split('\n').length}`;
    // B11: no user-visible literal, and every key the code names has a message.
    if (path.endsWith('.tsx')) {
      for (const match of text.matchAll(USER_TEXT_ATTRIBUTE)) {
        fail('B11', `${at(match.index)}: ${match[1]}="${match[3]}" is a literal; use t()`);
      }
      for (const match of text.matchAll(JSX_TEXT)) {
        fail('B11', `${at(match.index)}: the text "${match[1]}" is a literal; use t()`);
      }
      for (const match of text.matchAll(JSX_STRING)) {
        fail('B11', `${at(match.index)}: the text "${match[2]}" is a literal; use t()`);
      }
    }
    for (const match of text.matchAll(/\b(?:t|labelKey:)\(?\s*'([a-z][\w.-]*)'/g)) {
      if (!own.has(match[1]) && !known.has(match[1])) {
        fail('B11', `${at(match.index)}: the key ${match[1]} is in neither en.json nor the shell's catalogs`);
      }
    }
    // B12: no seeded route name or routed collection name as a literal: those are props.
    if (path !== B12_ALLOWED) {
      for (const match of text.matchAll(/(["'`])([^"'`\n$]+)\1/g)) {
        if (seeded.has(match[2])) {
          fail('B12', `${at(match.index)}: '${match[2]}' is a seeded route or collection name; take it from a prop`);
        }
      }
    }
    // R18: a URL attribute is a literal or the route table's own `navigation.href(…)`, never a bound
    // value. The one named exception is `pullRequestHref(…)` in R18_PULL_REQUEST_FILE (kn-dev spec
    // p3/15 C13, C15): a push's server-derived `pullRequestUrl`, linked only when it is `https` and
    // ends in that row's own repository and number. The other is `pngDataUri(…)` in R18_PNG_FILE
    // (kn-dev spec p6/12 C33): a preview page's image, shown only as a `data:image/png;base64,` URI.
    if (path.endsWith('.tsx')) {
      for (const match of text.matchAll(URL_ATTRIBUTE)) {
        const pullRequest = path === R18_PULL_REQUEST_FILE && /^\s*pullRequestHref\(/.test(match[2]);
        const png = path === R18_PNG_FILE && /^\s*pngDataUri\(/.test(match[2]);
        if (!/^\s*navigation\.href\(/.test(match[2]) && !pullRequest && !png) {
          fail('R18', `${at(match.index)}: ${match[1]}={${match[2].trim()}} may render a bound value as a URL`);
        }
      }
    }
  }
  return failures;
}

/** The setup sources of the repo at `root`, as `checkSetupSource` reads them. */
export function setupSources(root) {
  const src = join(root, 'mfe/setup/src');
  const read = (path) => readFileSync(join(root, path), 'utf8');
  const shellCatalogs = [
    'src/i18n/messages.ts',
    'src/auth/messages.ts',
    'src/boot/messages.ts',
    'node_modules/@kn/ui/src/messages.ts',
    'node_modules/@kn/blocks/src/messages.ts',
  ];
  return {
    exposes: readJson(join(root, 'mfe/setup/exposes.json')),
    messages: readJson(join(root, 'mfe/setup/messages/en.json')),
    known: new Set(shellCatalogs.flatMap((path) => catalogKeys(read(path)))),
    seeded: seededNames(readJson(join(root, 'test/fixtures/ui-routes.json'))),
    files: files(src)
      .filter((path) => /\.tsx?$/.test(path) && !/\.test\.tsx?$/.test(path) && path !== 'testing.tsx')
      .map((path) => ({ path: `mfe/setup/src/${path}`, text: read(`mfe/setup/src/${path}`) })),
  };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const dist = process.argv[2] ?? 'dist';
  const info = process.argv[3] ?? '.kn-build';
  const catalogFile = process.argv[4] ?? 'catalog/components.json';
  const sentinels = existsSync(catalogFile) ? descriptorSentinels(readJson(catalogFile)) : [];
  const { failures: built, endUserBytes, moduleBytes } = checkBundles({ dist, info, sentinels });
  const failures = [...built, ...checkSetupSource(setupSources(process.cwd()))];
  for (const failure of failures) {
    console.error(`check-bundles: ${failure}`);
  }
  if (failures.length > 0) {
    process.exit(1);
  }
  console.log(
    `check-bundles: B1–B6, B8–B13, B15, B16 and R18 pass; the end-user graph is ${endUserBytes} of ${END_USER_JS_BUDGET} bytes; the module facades are ${moduleBytes} of ${MODULE_FACADE_JS_BUDGET}`,
  );
}
