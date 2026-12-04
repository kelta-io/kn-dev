/**
 * Density (spec p2/23 → Shell → Density): how much room controls and table rows take, applied as
 * `data-density` on `<html>`. `styles/tokens.css` sets the control and table tokens per value;
 * `compact` has no rule of its own: it keeps the `:root` values, the look without the attribute.
 * The built-in default is `normal` (kn-dev spec ops/ui-ledger R20), which the shell sets.
 */
export const DENSITIES = ['compact', 'normal', 'comfortable'] as const;
export type Density = (typeof DENSITIES)[number];

/** The built-in density (kn-dev spec ops/ui-ledger R20): 40 px rows. A user keeps `compact` as their own value. */
export const DEFAULT_DENSITY: Density = 'normal';

export function isDensity(value: unknown): value is Density {
  return typeof value === 'string' && (DENSITIES as readonly string[]).includes(value);
}

/** Sets `data-density`; `null` removes it, which looks like `compact`. */
export function applyDensity(density: Density | null, root: HTMLElement = document.documentElement): void {
  if (density === null) {
    delete root.dataset.density;
  } else {
    root.dataset.density = density;
  }
}
