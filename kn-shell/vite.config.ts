import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { knShellHost } from '@kn/mfe-vite';
import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { defineConfig, type Plugin } from 'vite';
import { knModuleScope } from './scripts/module-scope.mjs';

const root = dirname(fileURLToPath(import.meta.url));

// `pnpm dev`: the app on Vite's dev server, with the API proxied to the dev stack's edge (kn-dev
// `docker compose up`) and the issuer reached on its own origin, as in production's split
// topology (spec p1/09a Topology 2). Dev-only values; no kn binary reads them.
const edge = process.env.KN_SHELL_DEV_EDGE ?? 'http://localhost:8080';
const issuerBase = process.env.KN_SHELL_DEV_ISSUER ?? `${edge}/auth`;

// Opt-in sibling SDK preview. Release builds keep the manifest's pinned dependencies.
const localSdk = process.env.KN_SHELL_LOCAL_SDK;
const localAliases = localSdk
  ? [
      { find: /^@kn\/ui$/, replacement: join(localSdk, 'packages/ui/src/index.ts') },
      { find: '@kn/ui/theme.css', replacement: join(localSdk, 'packages/ui/src/styles/theme.css') },
      { find: /^@kn\/blocks$/, replacement: join(localSdk, 'packages/blocks/src/index.ts') },
      { find: /^@kn\/formula$/, replacement: join(localSdk, 'packages/formula/src/index.ts') },
      { find: '@kn/blocks/sources.css', replacement: join(localSdk, 'packages/blocks/src/sources.css') },
      { find: /^@kn\/sdk\/react$/, replacement: join(localSdk, 'packages/sdk/src/react.ts') },
      { find: /^@kn\/sdk$/, replacement: join(localSdk, 'packages/sdk/src/index.ts') },
    ]
  : [];

/** Tailwind also needs the sibling's sources when Vite aliases its runtime modules. */
function localSdkSources(): Plugin {
  return {
    name: 'kn-shell-local-sdk-sources',
    enforce: 'pre',
    transform(code, id) {
      if (localSdk === undefined || id !== join(root, 'src/styles.css')) {
        return;
      }
      const sources = join(localSdk, 'packages').replaceAll('\\', '/');
      return `${code}\n@source ${JSON.stringify(sources)};\n`;
    },
  };
}

/**
 * The first-party bundles (spec p2/09a): each built into `dist/ui/<name>/` before the shell, which
 * pins its manifest and gives it the shared modules. `pnpm dev` serves the built files.
 */
const BUNDLES = [
  { name: 'setup', dir: join(root, 'dist/ui/setup'), exposesFile: join(root, 'mfe/setup/exposes.json') },
];

/** Serves a built bundle's files in dev, under the path the shell's loader asks for. */
function devBundles(): Plugin {
  return {
    name: 'kn-shell-dev-bundles',
    apply: 'serve',
    configureServer(server) {
      for (const bundle of BUNDLES) {
        server.middlewares.use(`/ui/${bundle.name}/`, (req, res, next) => {
          const file = join(bundle.dir, (req.url ?? '').split('?')[0] ?? '');
          if (!file.startsWith(`${bundle.dir}/`) || !existsSync(file)) {
            next();
            return;
          }
          res.setHeader('Content-Type', file.endsWith('.json') ? 'application/json' : 'text/javascript');
          res.setHeader('Cache-Control', 'no-cache');
          res.end(readFileSync(file));
        });
      }
    },
  };
}

/** Serves `/ui/shell/config.json` in dev, as the image's entrypoint does in production. */
function devConfig(): Plugin {
  return {
    name: 'kn-shell-dev-config',
    apply: 'serve',
    configureServer(server) {
      server.middlewares.use('/ui/shell/config.json', (_req, res) => {
        res.setHeader('Content-Type', 'application/json');
        res.setHeader('Cache-Control', 'no-cache');
        res.end(JSON.stringify({ issuerBase, clientId: 'kelta-platform', version: 'dev' }));
      });
    },
  };
}

export default defineConfig(({ command }) => ({
  // Production: every file under /ui/shell/ (spec p1/11 → Serving). Dev: the root, so every
  // `/{slug}/…` page reaches the app.
  base: command === 'build' ? '/ui/shell/' : '/',
  resolve: {
    alias: localAliases,
    dedupe: ['react', 'react-dom', '@tanstack/react-query'],
  },
  plugins: [
    react(),
    localSdkSources(),
    tailwindcss(),
    devConfig(),
    devBundles(),
    knShellHost({
      bundles: BUNDLES,
      root,
      hashesInclude: join(root, 'dist/nginx/kn-script-hashes.conf'),
      buildInfo: join(root, '.kn-build/shell.json'),
    }),
    // After knShellHost: the import map's `/ui/modules/` scope and the module facades (kn-dev spec p4/08 C11).
    knModuleScope({
      surfaceFile: join(root, 'catalog/module-surface.json'),
      hashesInclude: join(root, 'dist/nginx/kn-script-hashes.conf'),
      buildInfo: join(root, '.kn-build/shell.json'),
    }),
  ],
  build: {
    // The shell under /ui/shell/, next to each bundle's /ui/<name>/ (spec p2/09a → Serving).
    outDir: 'dist/ui/shell',
    assetsDir: 'assets',
    emptyOutDir: true,
    sourcemap: false,
    // No inline polyfill and no data: assets: index.html loads only /ui/shell/assets/… files.
    modulePreload: { polyfill: false },
    assetsInlineLimit: 0,
  },
  server: {
    port: 5173,
    strictPort: true,
    proxy: {
      '^/[^/]+/api(/|$)': { target: edge, changeOrigin: false, xfwd: true },
      '^/api(/|$)': { target: edge, changeOrigin: false, xfwd: true },
    },
  },
  preview: {
    port: 4173,
    strictPort: true,
  },
}));
