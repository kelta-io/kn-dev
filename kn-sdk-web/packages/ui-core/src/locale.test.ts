// @vitest-environment node
/**
 * The web's `Locale` on kn-protocol's host vectors (`ui/conformance/format/specs.json`, through the
 * symlink `format-conformance`; kn-dev spec p2/46 R11, R33).
 */
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import { type FormatSpec, intlLocale } from './locale.ts';

const here = path.dirname(fileURLToPath(import.meta.url));
const vectors = JSON.parse(readFileSync(path.resolve(here, 'format-conformance/specs.json'), 'utf8')) as {
  cases: { name: string; locale: string; spec: FormatSpec; expected: string }[];
  plurals: { locale: string; n: string; expected: string }[];
};

/** ICU versions differ in which space they draw. */
const spaces = (text: string) => text.replace(/[  ]/g, ' ');

describe('intlLocale', () => {
  for (const vector of vectors.cases) {
    it(`${vector.locale}: ${vector.name}`, () => {
      expect(spaces(intlLocale(vector.locale).format(JSON.stringify(vector.spec)))).toBe(spaces(vector.expected));
    });
  }
  for (const vector of vectors.plurals) {
    it(`${vector.locale}: plural of ${vector.n}`, () => {
      expect(intlLocale(vector.locale).plural(vector.n)).toBe(vector.expected);
    });
  }
  it('a spec that is not JSON shows the dash', () => {
    expect(intlLocale('en-US').format('{')).toBe('—');
  });
});
