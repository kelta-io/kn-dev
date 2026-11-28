// @kn/mfe-vite (kn-dev spec p2/09a, p4/08): the Vite plugins of the shell's first-party bundles.
// `knMfe` builds a first-party bundle; `knShellHost` gives the shell its facades, import map, CSP
// hash include and bundle map; `packModule` makes a publishable module directory, which holds no UI
// code (kn-dev spec p4/16: a module's UI is catalog views).

export { BUNDLE_MAP_ID, type HostBundle, type HostOptions, importMapScript, knShellHost } from './host.ts';
export {
  type BundleManifest,
  type ExposeKind,
  type ExposeSpec,
  entryName,
  knMfe,
  type MfeOptions,
  sharedImports,
} from './mfe.ts';
export { jcs, type PackedModule, packageDocument, packedModule, packModule, sha256, UI_CODE_RETIRED } from './pack.ts';
export { caretRange, facadeName, installedVersion, packageOf, SHARED_SPECIFIERS, sri } from './shared.ts';
