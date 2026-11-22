// kn-files' UI build (kn-dev spec p6/04 C15, spec p4/08 C21): `knModule` reads the components
// entry and the descriptors, builds the bundle and writes the package's `records/components.json`
// in kn-protocol, so the bundle and the package agree by construction. The bundle is part of the
// module version: it is written into kn-protocol `modules/kn-files/ui/` beside `package/` and
// pinned by the manifest's `ui`. `pnpm run check` fails when either is stale (`bundle.test.ts`).
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { knModule } from '@kn/mfe-vite';
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

const here = dirname(fileURLToPath(import.meta.url));
const moduleDir = join(here, '..', '..', 'kn-protocol', 'modules', 'kn-files');
/** Where the bundle goes; `bundle.test.ts` builds into a scratch directory to compare. */
const outDir = process.env.FILES_UI_OUT ?? join(moduleDir, 'ui');

export default defineConfig({
  root: here,
  build: { emptyOutDir: true },
  plugins: [
    react(),
    knModule({
      id: 'kn-files',
      version: '1.0.0',
      components: 'src/components.ts',
      descriptors: 'src/descriptors',
      outDir,
      componentsOut: join(moduleDir, 'package', 'records', 'components.json'),
      root: here,
    }),
  ],
});
