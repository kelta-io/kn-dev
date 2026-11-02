import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { knShellHost } from '@kn/mfe-vite';
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vitest/config';

const root = dirname(fileURLToPath(import.meta.url));

export default defineConfig({
  // The bundle map from each bundle's exposes.json: no build needed (`mode` is `test`).
  plugins: [
    react(),
    knShellHost({
      bundles: [{ name: 'setup', dir: join(root, 'dist/ui/setup'), exposesFile: join(root, 'mfe/setup/exposes.json') }],
      root,
      hashesInclude: join(root, '.kn-build/test/kn-script-hashes.conf'),
      buildInfo: join(root, '.kn-build/test/shell.json'),
    }),
  ],
  test: {
    environment: 'jsdom',
    setupFiles: ['./vitest.setup.ts'],
    include: ['src/**/*.test.{ts,tsx}', 'mfe/*/src/**/*.test.{ts,tsx}', 'packages/*/src/**/*.test.{ts,tsx}'],
    restoreMocks: true,
    coverage: {
      provider: 'v8',
      include: ['src/**/*.{ts,tsx}', 'mfe/*/src/**/*.{ts,tsx}', 'packages/*/src/**/*.{ts,tsx}'],
      exclude: ['**/*.test.{ts,tsx}', 'src/main.tsx', 'src/testing/**', 'mfe/*/src/testing.tsx'],
      reporter: ['text-summary', 'html'],
    },
  },
});
