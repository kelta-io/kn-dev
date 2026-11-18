import { describe, expect, it } from 'vitest';

import { configWorld } from '../../testing/config.ts';
import { cli } from '../../testing/seed.ts';
import { canonicalPretty } from './canonical.ts';

const PICKLIST = 'global-picklists';

describe('kelta config <type> get and schema (kn-dev spec p5/20 C19)', () => {
  it('canonical pretty item form in both modes', async () => {
    const { rt, config } = await configWorld();
    config.put(PICKLIST, { values: [{ b: 1, a: 2 }], name: 'p', displayName: 'P', empty: {}, none: [] });
    const expected = `{
  "displayName": "P",
  "empty": {},
  "name": "p",
  "none": [],
  "values": [
    {
      "a": 2,
      "b": 1
    }
  ]
}
`;
    for (const mode of ['text', 'json']) {
      rt.captured.out = '';
      expect(await cli(rt, ['config', PICKLIST, 'get', 'p', '--output', mode])).toBe(0);
      expect(rt.captured.out).toBe(expected);
    }
    expect(canonicalPretty({ é: 1, z: 2, '😀': 3, '￿': 4 })).toBe('{\n  "z": 2,\n  "é": 1,\n  "￿": 4,\n  "😀": 3\n}\n');
  });

  it('get then apply of the same item is unchanged', async () => {
    const { rt, config } = await configWorld();
    config.put(PICKLIST, { name: 'p', values: ['a'] });
    expect(await cli(rt, ['config', PICKLIST, 'get', 'p'])).toBe(0);
    rt.stdin = rt.captured.out;
    rt.captured.out = '';
    expect(await cli(rt, ['config', PICKLIST, 'apply', '-f', '-', '--yes'])).toBe(0);
    expect(rt.captured.out.trim()).toBe('unchanged');
  });

  it('missing key exits 4', async () => {
    const { rt } = await configWorld();
    expect(await cli(rt, ['config', PICKLIST, 'get', 'absent'])).toBe(4);
    expect(rt.captured.err).toContain('CONFIG_ITEM_NOT_FOUND');
  });

  it("schema prints the type's schema", async () => {
    const { rt, config } = await configWorld();
    expect(await cli(rt, ['config', PICKLIST, 'schema'])).toBe(0);
    expect(rt.captured.out).toBe(canonicalPretty(config.types[0]?.schema));
  });
});
