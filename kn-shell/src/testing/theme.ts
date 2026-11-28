// A test theme (kn-dev spec p2/23): a complete `ui-themes` row as the manifest serves one.
import { DARK, LIGHT } from '@kn/ui';
import type { UiTheme } from '../theme/apply.ts';

/** A complete theme, as the manifest serves one. */
export const THEME: UiTheme = {
  name: 'brand',
  tokens: { light: { ...LIGHT, primary: '#123456' }, dark: { ...DARK, primary: '#abcdef' } },
  logo: null,
  density: 'compact',
  defaultMode: 'system',
  scale: null,
  chart: null,
};
