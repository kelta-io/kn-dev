// Density (kn-dev spec p2/23 → Shell; R7): `data-density` on `<html>`, which `@kn/ui`'s tokens
// read for control and table sizes. The caller's `ui.density`, else the theme's, else `compact`,
// the catalog's look before themes.
import { DENSITIES, type Density, type UiTheme } from './apply.ts';

export const DENSITY_SETTING = 'ui.density';

export const isDensity = (value: unknown): value is Density => DENSITIES.some((density) => density === value);

/** The density to show: the user value, else the theme's, else `compact`. */
export function effectiveDensity(setting: unknown, theme: UiTheme | null): Density {
  if (isDensity(setting)) {
    return setting;
  }
  return theme?.density ?? 'compact';
}

export function applyDensity(density: Density, root: HTMLElement = document.documentElement): void {
  root.dataset.density = density;
}

export function clearDensity(root: HTMLElement = document.documentElement): void {
  delete root.dataset.density;
}
