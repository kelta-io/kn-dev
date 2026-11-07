// The setup bundle's test harness: the shell's harness (`src/testing/`, the one shell path a
// bundle's tests may import) with the bundle's keys loaded from source, as the loader would load
// them from the build. Never imported by bundle code.
import { type BundleKeys, renderShell } from '../../../src/testing/shell.tsx';
import exposes from '../exposes.json';

const MODULES: Readonly<Record<string, () => Promise<Readonly<Record<string, unknown>>>>> = {
  'src/SetupChrome.tsx': () => import('./SetupChrome.tsx'),
  'src/SetupHub.tsx': () => import('./SetupHub.tsx'),
  'src/core/wizard/CollectionWizard.tsx': () => import('./core/wizard/CollectionWizard.tsx'),
  'src/core/CollectionDetail.tsx': () => import('./core/CollectionDetail.tsx'),
  'src/core/ResourceBrowser.tsx': () => import('./core/ResourceBrowser.tsx'),
  'src/core/SearchSettings.tsx': () => import('./core/SearchSettings.tsx'),
  'src/core/ComponentDetail.tsx': () => import('./core/ComponentDetail.tsx'),
  'src/core/profiles/ProfileEditor.tsx': () => import('./core/profiles/ProfileEditor.tsx'),
  'src/core/actions.ts': () => import('./core/actions.ts'),
  'src/blocks/index.ts': () => import('./blocks/index.ts'),
};

type Expose = {
  readonly kind: 'page' | 'chrome' | 'action' | 'block';
  readonly entry: string;
  readonly export: string;
};
const EXPOSES: Readonly<Record<string, Expose>> = exposes as Record<string, Expose>;

/** The setup bundle's keys, loaded from source. */
export const SETUP_BUNDLE: BundleKeys = {
  kindOf: (key) => (Object.hasOwn(EXPOSES, key) ? EXPOSES[key]?.kind : undefined),
  load: async (key) => {
    const expose = EXPOSES[key];
    const load = expose === undefined ? undefined : MODULES[expose.entry];
    if (expose === undefined || load === undefined) {
      throw new Error(`the setup bundle does not expose ${key}`);
    }
    return (await load())[expose.export];
  },
};

/** Renders the signed-in shell at `path` with the setup bundle. */
export function renderSetup(path: string, options: Parameters<typeof renderShell>[1] = {}) {
  return renderShell(path, { bundles: SETUP_BUNDLE, ...options });
}
