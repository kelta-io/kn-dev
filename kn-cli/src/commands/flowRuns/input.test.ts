import { describe, expect, it } from 'vitest';

import { cli } from '../../testing/seed.ts';
import { bodyOf, world } from '../../testing/world.ts';
import { buildInput, coerceInput } from './input.ts';

const SCHEMA = {
  type: 'object',
  properties: {
    n: { type: 'integer' },
    x: { type: 'number' },
    ok: { type: 'boolean' },
    o: { type: 'object' },
    list: { type: 'array' },
    s: { type: ['string', 'null'] },
  },
  additionalProperties: false,
};

describe("a flow's input (kn-dev spec p5/21 C16)", () => {
  it('--set coerces by the input schema', () => {
    expect(
      buildInput(SCHEMA, {}, [
        ['n', '3'],
        ['x', '1.5'],
        ['ok', 'true'],
        ['o', '{"a":1}'],
        ['list', '[1]'],
        ['s', '42'],
      ]),
    ).toEqual({
      n: 3,
      x: 1.5,
      ok: true,
      o: { a: 1 },
      list: [1],
      s: '42',
    });
    expect(coerceInput(SCHEMA, 's', 'null')).toBeNull();
    for (const [key, raw] of [
      ['n', '1.2'],
      ['x', 'y'],
      ['ok', 'no'],
      ['o', '[]'],
      ['list', '{}'],
    ] as const) {
      expect(() => coerceInput(SCHEMA, key, raw), key).toThrow(/INVALID_VALUE/);
    }
  });

  it('an unknown key with additionalProperties false is UNKNOWN_FIELD', async () => {
    expect(() => coerceInput(SCHEMA, 'other', '1')).toThrow(/UNKNOWN_FIELD/);
    const { rt, fake } = await world();
    fake.flows.push({ id: 'f1', name: 'strict', inputSchema: SCHEMA });
    expect(await cli(rt, ['flow-runs', 'start', 'strict', '--set', 'other=1', '--output', 'json'])).toBe(2);
    expect(rt.captured.err).toContain('UNKNOWN_FIELD');
    expect(rt.requests.some((r) => r.method === 'POST')).toBe(false);
  });

  it('without a schema values are strings', () => {
    expect(
      buildInput(null, {}, [
        ['n', '3'],
        ['ok', 'true'],
      ]),
    ).toEqual({ n: '3', ok: 'true' });
    expect(buildInput({ type: 'object', properties: {} }, {}, [['extra', '1']])).toEqual({ extra: '1' });
  });

  it('--set merges over --input', async () => {
    const { rt, fake } = await world();
    fake.flows.push({
      id: 'f1',
      name: 'open',
      inputSchema: { type: 'object', properties: { n: { type: 'integer' } } },
    });
    expect(await cli(rt, ['flow-runs', 'start', 'open', '--input', '{"n":1,"m":"keep"}', '--set', 'n=2'])).toBe(0);
    expect((bodyOf(rt, 'POST', '/api/flow-runs') as { data: { attributes: unknown } }).data.attributes).toEqual({
      input: { n: 2, m: 'keep' },
    });
    expect(await cli(rt, ['flow-runs', 'start', 'open', '--input', '[1]'])).toBe(2);
  });
});
