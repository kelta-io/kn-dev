import '@testing-library/jest-dom/vitest';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { cleanup } from '@testing-library/react';
import { afterEach } from 'vitest';
import { resetMount } from './src/boot/mount.ts';
import { CORE_WASM } from './src/views/coreWasm.ts';

// The shared core's committed WASM (kn-dev spec p2/46): jsdom cannot fetch the module's own URL.
CORE_WASM.bytes = readFileSync(resolve(__dirname, '../kn-sdk-web/packages/ui-core/wasm/kn_ui_core_wasm_bg.wasm'));

afterEach(() => {
  cleanup();
  // Boot's mount is module state (kn-dev spec p9/10 R26): every test starts on a platform host.
  resetMount();
  // Every test starts in a fresh tab: an editor keeps what was not saved there (spec p8/45 R3).
  if (typeof window !== 'undefined') window.sessionStorage.clear();
});

// A `@vitest-environment node` file (the build plugins' tests) has no DOM to stub.
if (typeof window !== 'undefined') {
  // jsdom has no layout: Radix primitives ask for these.
  class ResizeObserverStub {
    observe(): void {}
    unobserve(): void {}
    disconnect(): void {}
  }
  globalThis.ResizeObserver ??= ResizeObserverStub;
  Range.prototype.getBoundingClientRect ??= () => new DOMRect();
  if (!Element.prototype.hasPointerCapture) {
    Element.prototype.hasPointerCapture = () => false;
    Element.prototype.releasePointerCapture = () => {};
    Element.prototype.scrollIntoView = () => {};
  }
  window.matchMedia ??= (query: string): MediaQueryList =>
    ({
      matches: false,
      media: query,
      onchange: null,
      addListener: () => {},
      removeListener: () => {},
      addEventListener: () => {},
      removeEventListener: () => {},
      dispatchEvent: () => false,
    }) as MediaQueryList;
}
