import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { DEFAULT_SCALE, FONT_STACKS, scaleVariables, toScale } from './scale.ts';
import {
  applyTokens,
  COLOR_TOKENS,
  CONTRAST_PAIRS,
  contrastRatio,
  DARK,
  LIGHT,
  mixColors,
  OPTIONAL_TOKENS,
  pairBackground,
  TINT_PERCENT,
  TONES,
  tokenVar,
} from './tokens.ts';

const css = readFileSync(join(import.meta.dirname, 'styles', 'tokens.css'), 'utf8');
/** kn-protocol's `ui-theme-tokens.v1`, read in place through `@kn/sdk`'s `src/schemas/` symlink (spec p2/23). */
const themeSchema = JSON.parse(
  readFileSync(join(import.meta.dirname, '../../sdk/src/schemas/ui-theme-tokens.v1.schema.json'), 'utf8'),
) as {
  'x-kn-contrast-pairs': unknown;
  examples: unknown[];
  $defs: { colorMap: { required: string[]; properties: Record<string, unknown> } };
};

function block(selector: string): Map<string, string> {
  const start = css.indexOf(selector);
  const body = css.slice(css.indexOf('{', start) + 1, css.indexOf('}', start));
  return new Map([...body.matchAll(/(--kn-color-[a-z-]+):\s*([^;]+);/g)].map((m) => [m[1] ?? '', (m[2] ?? '').trim()]));
}

describe('tokens', () => {
  it('every contrast pair passes in light and dark', () => {
    for (const [theme, map] of [
      ['light', LIGHT],
      ['dark', DARK],
    ] as const) {
      for (const pair of CONTRAST_PAIRS) {
        const background = pairBackground(map, pair) ?? '';
        const ratio = contrastRatio(map[pair.fg], background);
        expect(ratio, `${theme}: ${pair.fg} on ${pair.bg} = ${ratio.toFixed(2)}`).toBeGreaterThanOrEqual(pair.min);
      }
    }
  });

  it('the dark map passes every pair', () => {
    // Kn-dev spec ops/ui-ledger R2: the approved dark map, lowest input-border on surface.
    const ratios = CONTRAST_PAIRS.map((pair) => contrastRatio(DARK[pair.fg], pairBackground(DARK, pair) ?? ''));
    expect(Math.min(...ratios)).toBeCloseTo(3.88, 2);
  });

  it('each tone on its tint reaches 4.5', () => {
    // R4: a tone's background is color-mix(in srgb, tone 12%, surface), in both modes.
    for (const map of [LIGHT, DARK]) {
      for (const tone of ['success', 'info', 'warning', 'danger'] as const) {
        const tint = mixColors(map[tone], map.surface, TINT_PERCENT);
        expect(contrastRatio(map[tone], tint), `${tone} on ${tint}`).toBeGreaterThanOrEqual(4.5);
        expect(CONTRAST_PAIRS).toContainEqual({ fg: tone, bg: 'surface', tint: TINT_PERCENT, min: 4.5 });
      }
      // The neutral tone is muted-fg on accent (R5).
      expect(contrastRatio(map['muted-fg'], map.accent)).toBeGreaterThanOrEqual(4.5);
    }
    expect(TONES).toEqual(['success', 'info', 'warning', 'danger', 'neutral']);
  });

  it('a pair whose token a map lacks has no background to judge', () => {
    const { info: _info, ...withoutInfo } = LIGHT;
    expect(pairBackground(withoutInfo, { fg: 'info', bg: 'surface', tint: 12, min: 4.5 })).toBeUndefined();
    expect(pairBackground(withoutInfo, { fg: 'info', bg: 'surface', min: 4.5 })).toBe(LIGHT.surface);
    expect(mixColors('#000000', '#ffffff', 12)).toBe('#e0e0e0');
  });

  it('CSS variables equal tokens.ts', () => {
    const light = block(':root,');
    const dark = block('[data-theme="dark"]');
    const system = block(':root:not([data-theme="light"])');
    for (const token of COLOR_TOKENS) {
      expect(light.get(tokenVar(token)), token).toBe(LIGHT[token]);
      expect(dark.get(tokenVar(token)), token).toBe(DARK[token]);
      expect(system.get(tokenVar(token)), token).toBe(DARK[token]);
    }
  });

  it('pairs equal the schema annotation', () => {
    // Spec p2/23 R3: kn-core judges a theme by the annotation, the catalog by CONTRAST_PAIRS.
    expect(CONTRAST_PAIRS).toEqual(themeSchema['x-kn-contrast-pairs']);
    expect(themeSchema.examples[0]).toEqual({ light: LIGHT, dark: DARK });
    // A later token is optional, with the built-in value as its default (spec p2/23; ui-ledger R3).
    expect(themeSchema.$defs.colorMap.required).toEqual(
      COLOR_TOKENS.filter((token) => !OPTIONAL_TOKENS.includes(token)),
    );
    expect(Object.keys(themeSchema.$defs.colorMap.properties)).toEqual([...COLOR_TOKENS]);
    expect(OPTIONAL_TOKENS).toEqual(['info']);
  });

  it('a token map is applied through CSSOM and inserts no style element', () => {
    const before = document.querySelectorAll('style').length;
    applyTokens({ primary: '#123456' });
    expect(document.documentElement.style.getPropertyValue('--kn-color-primary')).toBe('#123456');
    expect(document.querySelectorAll('style').length).toBe(before);
    document.documentElement.style.removeProperty('--kn-color-primary');
  });
});

describe('scale (kn-dev spec ops/ui-portability R35, R36)', () => {
  const root = (() => {
    const start = css.indexOf(':root');
    return css.slice(css.indexOf('{', start) + 1, css.indexOf('}', start));
  })();
  const declared = new Map(
    [...root.matchAll(/(--kn-[a-z0-9-]+):\s*([^;]+);/g)].map((m) => [m[1] ?? '', (m[2] ?? '').trim()]),
  );

  it('CSS variables equal theme-scale-defaults.json', () => {
    const variables = scaleVariables(DEFAULT_SCALE);
    expect(Object.keys(variables).length).toBeGreaterThan(0);
    for (const [name, value] of Object.entries(variables)) {
      expect(declared.get(name), name).toBe(value);
    }
  });

  it('the built-in scale is the schema scale, member for member', () => {
    const scale = (themeSchema as unknown as { $defs: Record<string, { required: string[] }> }).$defs;
    expect(Object.keys(DEFAULT_SCALE).sort()).toEqual([...(scale.scale?.required ?? [])].sort());
    expect(DEFAULT_SCALE.typography.size.sm).toBe(13);
    // Kn-dev spec ops/ui-ledger R7: field values on a record use base (14).
    expect(DEFAULT_SCALE.typography.size.base).toBe(14);
    expect(DEFAULT_SCALE.radius).toEqual({ none: 0, sm: 4, md: 6, lg: 8 });
    expect(DEFAULT_SCALE.typography.lineHeight).toBe(1.45);
  });

  it('a family names a platform stack, never a web font', () => {
    const serif = scaleVariables({
      ...DEFAULT_SCALE,
      typography: { ...DEFAULT_SCALE.typography, family: { body: 'serif', heading: 'mono', mono: 'mono' } },
    });
    expect(serif['--kn-font-sans']).toBe(FONT_STACKS.serif);
    expect(serif['--kn-font-heading']).toBe(FONT_STACKS.mono);
    expect(Object.values(serif).join(' ')).not.toMatch(/url\(|@font-face/);
  });
});

describe('toScale (kn-dev spec ops/ui-portability R35): the schema check, on the client', () => {
  const with_ = (path: readonly string[], value: unknown): unknown => {
    const copy = structuredClone(DEFAULT_SCALE) as unknown as Record<string, unknown>;
    let at = copy;
    for (const key of path.slice(0, -1)) {
      at = at[key] as Record<string, unknown>;
    }
    const last = path[path.length - 1] as string;
    if (value === undefined) {
      delete at[last];
    } else {
      at[last] = value;
    }
    return copy;
  };

  it('the built-in scale is a scale', () => {
    expect(toScale(DEFAULT_SCALE)).toEqual(DEFAULT_SCALE);
  });

  it.each([
    ['a missing group', ['radius'], undefined],
    ['a missing step', ['typography', 'size', 'xl'], undefined],
    ['a size over 40', ['typography', 'size', 'base'], 41],
    ['a fractional size', ['typography', 'size', 'sm'], 13.5],
    ['a weight off the hundreds', ['typography', 'weight', 'bold'], 650],
    ['a family outside the enum', ['typography', 'family', 'body'], 'comic'],
    ['a line height under 1', ['typography', 'lineHeight'], 0.9],
    ['a spacing unit under 2', ['spacing', 'unit'], 1],
    ['a radius over 32', ['radius', 'lg'], 33],
    ['an unknown member', ['radius', 'xl'], 8],
  ])('%s is no scale', (_name, path, value) => {
    expect(toScale(with_(path, value))).toBeNull();
  });

  it('a non-object is no scale', () => {
    for (const value of [null, undefined, 'scale', [DEFAULT_SCALE], 4]) {
      expect(toScale(value)).toBeNull();
    }
  });
});
