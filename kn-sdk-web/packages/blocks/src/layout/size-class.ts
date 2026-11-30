/**
 * Container size classes (kn-dev spec p2/44 R2): a control lays out by the width of its own
 * container, not the window. compact below 600 logical points, medium from 600 to 839, expanded
 * from 840. Plan W5 may add classes but never move these boundaries.
 */
export type SizeClass = 'compact' | 'medium' | 'expanded';

export const COMPACT_BELOW = 600;
export const EXPANDED_FROM = 840;

/** The size class of a container `width` logical points wide. */
export function sizeClass(width: number): SizeClass {
  if (!Number.isFinite(width) || width < COMPACT_BELOW) return 'compact';
  return width < EXPANDED_FROM ? 'medium' : 'expanded';
}
