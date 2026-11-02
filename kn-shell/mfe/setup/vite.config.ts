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
