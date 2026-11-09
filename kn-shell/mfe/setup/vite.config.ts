// The setup bundle's build (spec p2/09a → Build, CI and release): a library build with
// `@kn/mfe-vite` into `dist/ui/setup/`, run by the root `pnpm run build` before the shell's.
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { type ExposeSpec, knMfe } from '@kn/mfe-vite';
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

const here = dirname(fileURLToPath(import.meta.url));
const shellRoot = join(here, '..', '..');
const read = (file: string): unknown => JSON.parse(readFileSync(file, 'utf8'));

export default defineConfig({
  // A CommonJS `require` of a shared package stays a `require` in a library build, and the browser
  // has none. zustand's `traditional` store, under `@xyflow/react`, reads
  // `use-sync-external-store/shim/with-selector`, which `require`s React; an ES module takes its
  // place (kn-dev spec p3/13 D26; `check-bundles` B13). `knMfe` defines `process.env.NODE_ENV`.
  resolve: {
    alias: [
      {
        find: /^use-sync-external-store\/shim\/with-selector(\.js)?$/,
        replacement: join(here, 'src', 'esm', 'with-selector.ts'),
      },
    ],
  },
  plugins: [
    react(),
    knMfe({
      name: 'setup',
      // One version covers the shell and its bundle.
      version: (read(join(shellRoot, 'package.json')) as { version: string }).version,
      exposes: read(join(here, 'exposes.json')) as Record<string, ExposeSpec>,
      root: here,
      outDir: join(shellRoot, 'dist', 'ui', 'setup'),
      buildInfo: join(shellRoot, '.kn-build', 'setup.json'),
    }),
  ],
});
