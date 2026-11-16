// The import map's module scope (kn-dev spec p4/08 C11, Annex F B4, B15, B16): a Vite plugin of the
// shell's build, after `@kn/mfe-vite`'s `knShellHost`. From the vendored module surface
// (`catalog/module-surface.json`, kn-protocol's `ui/module-surface.json`) it
//
// - adds one module facade entry per surface specifier, `shared-module-<name>`, exporting exactly
//   the surface's names for it, and one refusal stub, `shared-module-refused`, which throws when it
//   is evaluated. They are entries of the shell build outside the end-user graph, and they import
//   the same packages as the first-party facades, so they re-export the same chunks: the shell, its
//   bundles and every module run on one React;
// - adds `"scopes": {"/ui/modules/": {…}}` to the one inline import map `knShellHost` wrote: each
//   surface specifier to its module facade, every other top-level specifier to the refusal stub, so a
//   module that imports a first-party-only specifier fails to link instead of reaching a
//   first-party facade;
// - rewrites the nginx include with the hash of the whole map (the CSP's `{scriptHashes}`), and adds
//   the module facades to the build info `scripts/check-bundles.mjs` reads (B4, B15, B16).
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';

export const MODULE_SCOPE = '/ui/modules/';
const FACADE = 'kn-module-facade:';
const REFUSED = 'kn-module-refused';
export const REFUSED_ENTRY = 'shared-module-refused';

/** The module facade entry name of a specifier: `react/jsx-runtime` → `shared-module-react-jsx-runtime`. */
export function moduleFacadeName(specifier) {
  return `shared-module-${specifier.replace(/^@/, '').replace(/[^a-z0-9]+/gi, '-')}`;
}

/** A module facade's code: exactly the surface's names, re-exported from the shared package. */
export function moduleFacadeCode(specifier, names) {
  return `export { ${[...names].sort().join(', ')} } from '${specifier}';\n`;
}

/** The refusal stub: evaluating it throws, and it exports nothing, so a named import fails to link. */
export const REFUSED_CODE =
  "throw new Error('kn-shell: a module imported a specifier that is not on the module surface (kn-dev spec p4/08 C11)');\n";

/** `map` (`{imports}`) with the module scope: surface specifiers to `facades`, every other one to `refused`. */
export function withModuleScope(map, facades, refused) {
  const scope = {};
  for (const specifier of Object.keys(map.imports ?? {})) {
    scope[specifier] = Object.hasOwn(facades, specifier) ? facades[specifier] : refused;
  }
  for (const [specifier, url] of Object.entries(facades)) {
    scope[specifier] = url;
  }
  const sorted = Object.fromEntries(Object.entries(scope).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)));
  return { imports: map.imports ?? {}, scopes: { [MODULE_SCOPE]: sorted } };
}

const IMPORT_MAP = /<script type="importmap">([\s\S]*?)<\/script>/;
const sri = (text) => `sha256-${createHash('sha256').update(text).digest('base64')}`;

/**
 * @param {{ surfaceFile: string, hashesInclude: string, buildInfo: string }} options
 * @returns {import('vite').Plugin}
 */
export function knModuleScope(options) {
  const surface = JSON.parse(readFileSync(options.surfaceFile, 'utf8'));
  const specifiers = Object.keys(surface.specifiers).sort();
  let base = '/';
  let importMap = '';
  return {
    name: 'kn-shell-module-scope',
    config: (_user, env) => {
      if (env.command !== 'build' || env.mode === 'test') {
        return {};
      }
      const input = { [REFUSED_ENTRY]: REFUSED };
      for (const specifier of specifiers) {
        input[moduleFacadeName(specifier)] = `${FACADE}${specifier}`;
      }
      return { build: { rolldownOptions: { input } } };
    },
    configResolved(resolved) {
      base = resolved.base;
    },
    resolveId(id) {
      return id === REFUSED || id.startsWith(FACADE) ? `\0${id}` : undefined;
    },
    load(id) {
      if (id === `\0${REFUSED}`) {
        return { code: REFUSED_CODE, moduleSideEffects: true };
      }
      if (id.startsWith(`\0${FACADE}`)) {
        const specifier = id.slice(FACADE.length + 1);
        const entry = surface.specifiers[specifier];
        if (entry === undefined) {
          throw new Error(`${specifier} is not on the module surface`);
        }
        return moduleFacadeCode(specifier, entry.exports);
      }
      return undefined;
    },
    transformIndexHtml: {
      order: 'post',
      handler(html, context) {
        const match = IMPORT_MAP.exec(html);
        if (match === null) {
          throw new Error('index.html has no import map: knShellHost must run first');
        }
        const facades = {};
        let refused;
        if (context.bundle === undefined) {
          // Dev: virtual modules Vite serves.
          for (const specifier of specifiers) {
            facades[specifier] = `/@id/__x00__${FACADE}${specifier}`;
          }
          refused = `/@id/__x00__${REFUSED}`;
        } else {
          const entry = (name) => {
            const chunk = Object.values(context.bundle).find(
              (file) => file.type === 'chunk' && file.isEntry && file.name === name,
            );
            if (chunk === undefined) {
              throw new Error(`no chunk for the entry ${name}`);
            }
            return `${base}${chunk.fileName}`;
          };
          for (const specifier of specifiers) {
            facades[specifier] = entry(moduleFacadeName(specifier));
          }
          refused = entry(REFUSED_ENTRY);
        }
        importMap = JSON.stringify(withModuleScope(JSON.parse(match[1]), facades, refused));
        return html.replace(IMPORT_MAP, () => `<script type="importmap">${importMap}</script>`);
      },
    },
    writeBundle: {
      order: 'post',
      sequential: true,
      handler(_output, bundle) {
        // The include `knShellHost` wrote holds the hash of the map without the scope.
        writeFileSync(
          options.hashesInclude,
          `# Generated by kn-shell's build (kn-dev spec p2/09a D3, p4/08 C11): the hash of index.html's inline import map.\nadd_header Kn-Script-Hashes "'${sri(importMap)}'" always;\n`,
        );
        const chunkOf = (name) =>
          Object.values(bundle).find((file) => file.type === 'chunk' && file.isEntry && file.name === name);
        const info = JSON.parse(readFileSync(options.buildInfo, 'utf8'));
        info.importMap = importMap;
        info.moduleSurface = surface;
        info.moduleFacades = Object.fromEntries(
          specifiers.map((specifier) => {
            const chunk = chunkOf(moduleFacadeName(specifier));
            return [specifier, { file: chunk?.fileName, exports: [...(chunk?.exports ?? [])].sort() }];
          }),
        );
        info.moduleRefused = chunkOf(REFUSED_ENTRY)?.fileName;
        writeFileSync(options.buildInfo, `${JSON.stringify(info, null, 2)}\n`);
      },
    },
  };
}
