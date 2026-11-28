// Density (kn-dev spec p2/23 → Shell; R7): `data-density` on `<html>`, which `@kn/ui`'s tokens
// read for control and table sizes. The caller's `ui.density`, else the theme's, else `compact`,
// the catalog's look before themes: `@kn/ui`'s pure resolution (kn-dev spec ops/ui-portability
// R21), drawn by `@kn/ui`'s `applyDensity`.
import { applyDensity as drawDensity } from '@kn/ui';
import { DENSITIES, type Density } from './apply.ts';

export { effectiveDensity } from '@kn/ui';

export const DENSITY_SETTING = 'ui.density';

export const isDensity = (value: unknown): value is Density => DENSITIES.some((density) => density === value);

export function applyDensity(density: Density, root?: HTMLElement): void {
  drawDensity(density, root);
}

export function clearDensity(root?: HTMLElement): void {
  drawDensity(null, root);
}
