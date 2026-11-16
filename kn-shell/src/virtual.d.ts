// The virtual modules `@kn/mfe-vite`'s `knShellHost` provides (spec p2/09a → Pinning).
declare module 'virtual:kn-bundle-map' {
  import type { BundleRef, SharedModule } from './boot/bundles.ts';

  export const BUNDLES: readonly BundleRef[];
  export const SHARED: Readonly<Record<string, SharedModule>>;
}
