import { describe, expect, it } from 'vitest';

import { configWorld } from '../../testing/config.ts';
import { cli } from '../../testing/seed.ts';
import { applyEdits, editedPointers, flagsOf, kebab, parseFlag } from './flags.ts';

const SCHEMA = {
  type: 'object',
  properties: {
    name: { type: 'string' },
    displayName: { type: ['string', 'null'] },
    sortOrder: { type: 'integer' },
    weight: { type: 'number' },
    restricted: { type: 'boolean' },
    colour: { type: 'string', enum: ['red', 'green'] },
    values: { type: 'array' },
    meta: { type: 'object' },
    either: { type: ['string', 'integer'] },
    createdAt: { type: 'string', readOnly: true },
    file: { type: 'string' },
    dryRun: { type: 'boolean' },
    profile: { type: 'string' },
    $id: { type: 'string' },
  },
};

describe('generated flags (kn-dev spec p5/20 C12)', () => {
  it('scalar top-level properties only', () => {
    expect(flagsOf(SCHEMA).map((f) => f.property)).toEqual([
      'colour',
      'displayName',
      'name',
      'restricted',
      'sortOrder',
      'weight',
    ]);
    expect(flagsOf(null)).toEqual([]);
    expect(flagsOf({ type: 'object' })).toEqual([]);
  });

  it('kebab-case names', () => {
    expect(kebab('displayName')).toBe('display-name');
    expect(kebab('naturalKeySeparator')).toBe('natural-key-separator');
    expect(flagsOf(SCHEMA).find((f) => f.property === 'sortOrder')?.flag).toBe('--sort-order');
  });

  it('integer, number, boolean and enum parsing', () => {
    const flag = (property: string) => {
      const found = flagsOf(SCHEMA).find((f) => f.property === property);
      if (found === undefined) throw new Error(property);
      return found;
    };
    expect(parseFlag(flag('sortOrder'), '-12')).toBe(-12);
    expect(parseFlag(flag('weight'), '1.5e2')).toBe(150);
    expect(parseFlag(flag('restricted'), 'false')).toBe(false);
    expect(parseFlag(flag('colour'), 'red')).toBe('red');
    expect(parseFlag(flag('name'), '0012')).toBe('0012');
    for (const [property, bad] of [
      ['sortOrder', '1.5'],
      ['sortOrder', '012'],
      ['sortOrder', 'x'],
      ['weight', '.5'],
      ['weight', 'NaN'],
      ['restricted', 'yes'],
      ['restricted', 'TRUE'],
      ['colour', 'blue'],
    ] as const) {
      expect(() => parseFlag(flag(property), bad), `${property} ${bad}`).toThrow(
        expect.objectContaining({ code: 'INVALID_ARGUMENTS' }),
      );
    }
  });

  it('a colliding name gets no flag', () => {
    const names = flagsOf(SCHEMA).map((f) => f.flag);
    for (const fixed of ['--file', '--dry-run', '--profile']) expect(names).not.toContain(fixed);
  });

  it('readOnly properties get no flag', () => {
    expect(flagsOf(SCHEMA).map((f) => f.property)).not.toContain('createdAt');
  });

  it('--unset removes the property', async () => {
    const edits = { set: new Map<string, unknown>([['a', 1]]), unset: ['b', 'x/y'] };
    expect(applyEdits({ a: 0, b: 2, c: 3 }, edits)).toEqual({ a: 1, c: 3 });
    expect(editedPointers(edits)).toEqual(['/a', '/b', '/x~1y']);
    const { rt, config } = await configWorld();
    config.put('global-picklists', { name: 'p', displayName: 'P', values: [] });
    expect(await cli(rt, ['config', 'global-picklists', 'apply', 'p', '--unset', 'displayName', '--yes'])).toBe(0);
    expect(config.items.get('global-picklists')?.get('p')).toEqual({ name: 'p', values: [] });
  });

  it('a flag value of the wrong type is refused before any write request', async () => {
    const { rt, config } = await configWorld();
    expect(await cli(rt, ['config', 'global-picklists', 'apply', '--name', 'p', '--sort-order', 'x', '--yes'])).toBe(2);
    expect(rt.captured.err).toContain('INVALID_ARGUMENTS');
    expect(config.plans).toEqual([]);
  });
});
