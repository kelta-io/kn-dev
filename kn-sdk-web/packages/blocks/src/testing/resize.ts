import { vi } from 'vitest';

/**
 * jsdom has no layout: a `ResizeObserver` that reports `width` when a block observes its root, so
 * `useSizeClass` (kn-dev spec p2/44 R2) lays the block out at that width's size class.
 */
export function observedWidth(width: number): void {
  vi.stubGlobal(
    'ResizeObserver',
    class {
      readonly #callback: ResizeObserverCallback;
      constructor(callback: ResizeObserverCallback) {
        this.#callback = callback;
      }
      observe(): void {
        this.#callback([{ contentRect: { width } } as ResizeObserverEntry], this as unknown as ResizeObserver);
      }
      disconnect(): void {}
      unobserve(): void {}
    },
  );
}
