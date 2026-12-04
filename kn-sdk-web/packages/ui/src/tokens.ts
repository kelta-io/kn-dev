/**
 * Design tokens (spec p1/11 → Theming): every color the catalog uses, light and dark. The CSS
 * custom properties in `styles/tokens.css` carry the same values (`tokens.test.ts` checks), and
 * `applyTokens` sets a token map through CSSOM, which is how a tenant theme (Phase 2
 * `ui-themes`) will arrive: as data, never as a style element. The built-in maps are Ledger's (kn-dev
 * spec ops/ui-ledger R1–R3): a cool neutral canvas, a blue action color and five status tones, AA in
 * both modes. `info` came later, so it is optional in a stored theme (`ui-theme-tokens.v1`): a theme
 * without it draws the built-in value.
 */
export const COLOR_TOKENS = [
  'bg',
  'surface',
  'muted',
  'accent',
  'fg',
  'muted-fg',
  'border',
  'input-border',
  'primary',
  'primary-hover',
  'primary-fg',
  'danger',
  'danger-fg',
  'success',
  'warning',
  'info',
  'ring',
] as const;

export type ColorToken = (typeof COLOR_TOKENS)[number];
export type TokenMap = Readonly<Record<ColorToken, string>>;

export const LIGHT: TokenMap = {
  bg: '#f4f6f8',
  surface: '#ffffff',
  muted: '#fafbfc',
  accent: '#e9ecf0',
  fg: '#161a21',
  'muted-fg': '#5b6472',
  border: '#dce0e6',
  'input-border': '#828a98',
  primary: '#3554d1',
  'primary-hover': '#2a44b0',
  'primary-fg': '#ffffff',
  danger: '#b42318',
  'danger-fg': '#ffffff',
  success: '#1c6b45',
  warning: '#8a5300',
  info: '#0b5a93',
  ring: '#3554d1',
};

export const DARK: TokenMap = {
  bg: '#0f1217',
  surface: '#171b22',
  muted: '#1c2029',
  accent: '#262b35',
  fg: '#e8ebf0',
  'muted-fg': '#9ca5b4',
  border: '#2c323d',
  'input-border': '#6f7889',
  primary: '#8fa2ff',
  'primary-hover': '#aab8ff',
  'primary-fg': '#0f1530',
  danger: '#ff8f87',
  'danger-fg': '#2a0f0d',
  success: '#5fd39b',
  warning: '#f0b75a',
  info: '#6cb8f0',
  ring: '#8fa2ff',
};

/** Tokens a later catalog added: optional in a stored theme, the built-in value when absent (spec p2/23). */
export const OPTIONAL_TOKENS: ReadonlyArray<ColorToken> = ['info'];

/** The status tones (kn-dev spec ops/ui-ledger R5): a dot and a label on the tone's tint, never color alone. */
export const TONES = ['success', 'info', 'warning', 'danger', 'neutral'] as const;
export type Tone = (typeof TONES)[number];

/** The share of a tone in its tint: `color-mix(in srgb, <tone> 12%, surface)` (R4). */
export const TINT_PERCENT = 12;

/** The CSS custom property of a color token. */
export function tokenVar(token: ColorToken): string {
  return `--kn-color-${token}`;
}

/**
 * Text/background pairs the catalog draws, with the contrast each must reach. A pair with `tint`
 * is a tone on its tint: the background is `fg` mixed `tint`% into `bg` (R4), as `pairBackground`
 * computes it. kn-protocol's `x-kn-contrast-pairs` equals this list (tokens.test.ts).
 */
export interface ContrastPair {
  readonly fg: ColorToken;
  readonly bg: ColorToken;
  readonly min: number;
  readonly tint?: number;
}

export const CONTRAST_PAIRS: ReadonlyArray<ContrastPair> = [
  { fg: 'fg', bg: 'bg', min: 4.5 },
  { fg: 'fg', bg: 'surface', min: 4.5 },
  { fg: 'fg', bg: 'muted', min: 4.5 },
  { fg: 'fg', bg: 'accent', min: 4.5 },
  { fg: 'muted-fg', bg: 'bg', min: 4.5 },
  { fg: 'muted-fg', bg: 'surface', min: 4.5 },
  // The neutral tone (R5).
  { fg: 'muted-fg', bg: 'accent', min: 4.5 },
  { fg: 'primary', bg: 'bg', min: 4.5 },
  { fg: 'primary', bg: 'surface', min: 4.5 },
  { fg: 'primary-fg', bg: 'primary', min: 4.5 },
  { fg: 'primary-fg', bg: 'primary-hover', min: 4.5 },
  { fg: 'danger', bg: 'bg', min: 4.5 },
  { fg: 'danger-fg', bg: 'danger', min: 4.5 },
  { fg: 'success', bg: 'bg', min: 4.5 },
  { fg: 'warning', bg: 'bg', min: 4.5 },
  { fg: 'info', bg: 'bg', min: 4.5 },
  { fg: 'info', bg: 'surface', min: 4.5 },
  // Each tone on its tint (R4).
  { fg: 'success', bg: 'surface', tint: 12, min: 4.5 },
  { fg: 'info', bg: 'surface', tint: 12, min: 4.5 },
  { fg: 'warning', bg: 'surface', tint: 12, min: 4.5 },
  { fg: 'danger', bg: 'surface', tint: 12, min: 4.5 },
  // Non-text contrast (WCAG 1.4.11): focus rings and input borders.
  { fg: 'ring', bg: 'bg', min: 3 },
  { fg: 'ring', bg: 'surface', min: 3 },
  { fg: 'input-border', bg: 'bg', min: 3 },
  { fg: 'input-border', bg: 'surface', min: 3 },
];

/** `a` mixed `percent`% into `b`, channel by channel in sRGB, rounded to `#rrggbb` (CSS `color-mix(in srgb, …)`). */
export function mixColors(a: string, b: string, percent: number): string {
  const part = (hex: string, offset: number) => Number.parseInt(hex.slice(offset, offset + 2), 16);
  return `#${[1, 3, 5]
    .map((offset) =>
      Math.round((part(a, offset) * percent + part(b, offset) * (100 - percent)) / 100)
        .toString(16)
        .padStart(2, '0'),
    )
    .join('')}`;
}

/** The background a pair is judged on: its `bg` token, or the tone's tint over it. */
export function pairBackground(map: Partial<TokenMap>, pair: ContrastPair): string | undefined {
  const bg = map[pair.bg];
  const fg = map[pair.fg];
  if (pair.tint === undefined || bg === undefined) {
    return bg;
  }
  return fg === undefined ? undefined : mixColors(fg, bg, pair.tint);
}

function channel(value: number): number {
  const c = value / 255;
  return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
}

function luminance(hex: string): number {
  const match = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(hex);
  if (match === null) {
    throw new Error(`not a #rrggbb color: ${hex}`);
  }
  const [r, g, b] = [match[1], match[2], match[3]].map((part) => channel(Number.parseInt(part ?? '0', 16)));
  return 0.2126 * (r ?? 0) + 0.7152 * (g ?? 0) + 0.0722 * (b ?? 0);
}

/** WCAG 2.x contrast ratio of two `#rrggbb` colors. */
export function contrastRatio(a: string, b: string): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return ((hi ?? 0) + 0.05) / ((lo ?? 0) + 0.05);
}

/**
 * Applies a (partial) token map to an element through CSSOM (`style.setProperty`), the only way
 * the shell changes a theme at run time: no style element is inserted (spec C14).
 */
export function applyTokens(map: Partial<TokenMap>, element: HTMLElement = document.documentElement): void {
  for (const token of COLOR_TOKENS) {
    const value = map[token];
    if (value !== undefined) {
      element.style.setProperty(tokenVar(token), value);
    }
  }
}
