/**
 * The size classes of kn-dev spec p2/44 R2: a control lays out by its own container's width,
 * in logical points. Pure; the web feeds it from a `ResizeObserver` (`useSizeClass`).
 */
export type SizeClass = 'compact' | 'medium' | 'expanded';

/** Where medium starts. */
export const MEDIUM_FROM = 600;
/** Where expanded starts. */
export const EXPANDED_FROM = 840;

/** compact below 600, medium from 600 to 839, expanded from 840. */
export function sizeClass(width: number): SizeClass {
  if (width >= EXPANDED_FROM) return 'expanded';
  if (width >= MEDIUM_FROM) return 'medium';
  return 'compact';
}
