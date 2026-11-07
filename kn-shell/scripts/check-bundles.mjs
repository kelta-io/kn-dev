// The build checks of the shell and its bundles (spec p2/09a → Build, CI and release; B1–B8, B7 is
// Biome's; B9 is kn-dev spec p2/09's S3). `pnpm run build` runs it after both builds, on `dist/` and the graphs the builds wrote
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
 * and gallery renderers), which the `kn.record-list` page's chunk carries.
 */
export const END_USER_JS_BUDGET = 901_361;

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
export function checkBundles({ dist, info, budget = END_USER_JS_BUDGET, sentinels = [] }) {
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
    try {
      imports = JSON.parse(map.text).imports ?? {};
    } catch {
      fail('B4', 'the import map is not JSON');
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
  return { failures, endUserBytes: bytes };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const dist = process.argv[2] ?? 'dist';
  const info = process.argv[3] ?? '.kn-build';
  const catalogFile = process.argv[4] ?? 'catalog/components.json';
  const sentinels = existsSync(catalogFile) ? descriptorSentinels(readJson(catalogFile)) : [];
  const { failures, endUserBytes } = checkBundles({ dist, info, sentinels });
  for (const failure of failures) {
    console.error(`check-bundles: ${failure}`);
  }
  if (failures.length > 0) {
    process.exit(1);
  }
  console.log(
    `check-bundles: B1–B6, B8, B9 pass; the end-user graph is ${endUserBytes} of ${END_USER_JS_BUDGET} bytes`,
  );
}
