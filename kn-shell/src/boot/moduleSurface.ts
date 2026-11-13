// The module surface (kn-dev spec p4/08 C12, Annex A): kn-protocol's `ui/module-surface.json`,
// vendored byte for byte as `catalog/module-surface.json` (kn-dev's `distribution.py check` compares
// it with the pinned kn-core's copy). The loader checks a module bundle's `shared` against it
// (C9), and the build makes the module facades of the import map's `/ui/modules/` scope from it
// (C11, `scripts/moduleScope.ts`).
import surface from '../../catalog/module-surface.json' with { type: 'json' };
import type { ModuleSurface } from './bundles.ts';

export const MODULE_SURFACE: ModuleSurface = surface as ModuleSurface;
