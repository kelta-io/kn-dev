import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { defineConfig, type Plugin } from 'vite';

// `pnpm dev`: the app on Vite's dev server, with the API proxied to the dev stack's edge (kn-dev
// `docker compose up`) and the issuer reached on its own origin, as in production's split
// topology (spec p1/09a Topology 2). Dev-only values; no kn binary reads them.
const edge = process.env.KN_SHELL_DEV_EDGE ?? 'http://localhost:8080';
const issuerBase = process.env.KN_SHELL_DEV_ISSUER ?? `${edge}/auth`;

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
  plugins: [react(), tailwindcss(), devConfig()],
  build: {
    outDir: 'dist',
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
