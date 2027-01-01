/**
 * The pattern of each series slot (kn-dev spec p11/04 R30): a tile over the slot's colour, drawn in
 * forced colours and in print only, where two neighbours of the palette may look alike. A mark keeps
 * its colour class and adds `PATTERNED`, which takes the tile from `style`.
 */
import { CHART_PATTERNS } from '@kn/ui';
import type { CSSProperties, ReactNode } from 'react';

/** Draws the mark's tile instead of its colour where colours may not tell. */
export const PATTERNED =
  'print:[fill:var(--kn-chart-tile)] print:[fill-opacity:1] forced-colors:[fill:var(--kn-chart-tile)] forced-colors:[fill-opacity:1]';

export interface Patterns {
  /** Whether slot `index` has a tile: never with one series, nor for a plain slot. */
  has(index: number): boolean;
  style(index: number): CSSProperties | undefined;
}

export function patternsOf(id: string, count: number): Patterns {
  const slot = (index: number) => index % CHART_PATTERNS.length;
  const has = (index: number) => count > 1 && CHART_PATTERNS[slot(index)]?.path !== '';
  return {
    has,
    style: (index) =>
      has(index) ? ({ '--kn-chart-tile': `url("#${id}-${slot(index)}")` } as CSSProperties) : undefined,
  };
}

/** The tiles of a chart of `count` series or parts, in a drawing of no size. */
export function PatternTiles({
  id,
  count,
  fills,
}: {
  readonly id: string;
  readonly count: number;
  readonly fills: readonly string[];
}): ReactNode {
  if (count < 2) return null;
  return (
    <svg width="0" height="0" aria-hidden="true" className="absolute">
      <defs>
        {CHART_PATTERNS.slice(0, count).map((tile, slot) =>
          tile.path === '' ? null : (
            <pattern
              key={tile.path}
              id={`${id}-${slot}`}
              width={tile.size}
              height={tile.size}
              patternUnits="userSpaceOnUse"
            >
              <rect width={tile.size} height={tile.size} className={fills[slot]} />
              <path d={tile.path} strokeWidth={tile.width} strokeLinecap="round" fill="none" className="stroke-bg" />
            </pattern>
          ),
        )}
      </defs>
    </svg>
  );
}
