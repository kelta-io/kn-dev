// kn-observability's UI build (kn-dev spec p5/17 C26, spec p4/08 C21): `knModule` reads the
// components entry and the descriptors, builds the bundle into `dist/ui/` and writes the
// package's `records/components.json` in kn-protocol, so the bundle and the package agree by
// construction. The bundle itself is part of the module version (spec C22): it is written into
// kn-protocol `modules/kn-observability/ui/` beside `package/`, pinned by the manifest's `ui`, and
// embedded by the crate's build. `pnpm run check` fails when either is stale (`bundle.test.ts`).
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { knModule } from '@kn/mfe-vite';
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

const here = dirname(fileURLToPath(import.meta.url));
const moduleDir = join(here, '..', '..', 'kn-protocol', 'modules', 'kn-observability');
/** Where the bundle goes; `bundle.test.ts` builds into a scratch directory to compare. */
const outDir = process.env.OBSERVABILITY_UI_OUT ?? join(moduleDir, 'ui');

export default defineConfig({
  root: here,
  build: { emptyOutDir: true },
  plugins: [
    react(),
    knModule({
      id: 'kn-observability',
      version: '1.1.2',
      components: 'src/components.ts',
      descriptors: 'src/descriptors',
      outDir,
      componentsOut: join(moduleDir, 'package', 'records', 'components.json'),
      root: here,
    }),
  ],
});
