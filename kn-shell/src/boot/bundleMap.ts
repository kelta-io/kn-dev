// The build-time bundle map (spec p2/09a → Pinning; D5): for each first-party bundle, its
// manifest's URL and hash and the keys it exposes, and the shared modules the shell gives bundles
// (versions and facade exports). `@kn/mfe-vite`'s `knShellHost` generates the virtual module from
// each bundle's built `ui-manifest.json`; about 300 bytes of data, no bundle code.
import { BUNDLES, SHARED } from 'virtual:kn-bundle-map';
import type { BundleRef, SharedModule } from './bundles.ts';

export const BUNDLE_MAP: readonly BundleRef[] = BUNDLES;
export const SHARED_MODULES: Readonly<Record<string, SharedModule>> = SHARED;
