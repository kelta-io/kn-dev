import { describe, expect, it } from 'vitest';

import { cli } from '../../testing/seed.ts';
import { bodyOf, sent, world } from '../../testing/world.ts';
import { coerce } from './coerce.ts';
import type { FieldDescriptor } from './definition.ts';

function field(type: string, extra: Partial<FieldDescriptor> = {}): FieldDescriptor {
  return { name: 'f', type, required: false, isRelationship: false, systemMaintained: false, ...extra };
}

describe('field values (kn-dev spec p5/21 C9)', () => {
  it('each field type coerces', () => {
    expect(coerce(field('INTEGER'), '42')).toBe(42);
    expect(coerce(field('LONG'), '-7')).toBe(-7);
    expect(coerce(field('DOUBLE'), '1.5')).toBe(1.5);
    expect(coerce(field('PERCENT'), '0.25')).toBe(0.25);
    expect(coerce(field('BOOLEAN'), 'true')).toBe(true);
    expect(coerce(field('BOOLEAN'), 'false')).toBe(false);
    expect(coerce(field('JSON'), '{"a":1}')).toEqual({ a: 1 });
    expect(coerce(field('ARRAY'), '[1,"x"]')).toEqual([1, 'x']);
    expect(coerce(field('STRING'), '42')).toBe('42');
    expect(coerce(field('PICKLIST'), 'won')).toBe('won');
  });

  it('money', () => {
    // A cell is "<amount> <CODE>"; a fixed-currency field also takes the bare amount.
    expect(coerce(field('MONEY'), '12.50 USD')).toEqual({ amount: '12.50', currency: 'USD' });
    expect(coerce(field('MONEY'), '1200 JPY')).toEqual({ amount: '1200', currency: 'JPY' });
    expect(coerce(field('MONEY'), '-0.5  EUR')).toEqual({ amount: '-0.5', currency: 'EUR' });
    expect(coerce(field('MONEY', { fixedCurrency: 'EUR' }), '12.50')).toEqual({ amount: '12.50', currency: 'EUR' });
    expect(coerce(field('MONEY', { fixedCurrency: 'EUR' }), '12.50 USD')).toEqual({
      amount: '12.50',
      currency: 'USD',
    });
    expect(coerce(field('MONEY'), 'null')).toBeNull();
    for (const raw of ['12.50', '12.50 usd', '12.50 US', '2e3 USD', '+1 USD', '1 USD x', 'USD', '']) {
      expect(() => coerce(field('MONEY'), raw), raw).toThrow(/INVALID_VALUE/);
    }
  });

  it('null on every type', () => {
    for (const type of ['INTEGER', 'LONG', 'DOUBLE', 'BOOLEAN', 'JSON', 'ARRAY', 'STRING', 'LOOKUP']) {
      expect(coerce(field(type, { isRelationship: type === 'LOOKUP' }), 'null')).toBeNull();
    }
  });

  it('a bad integer, number or boolean is INVALID_VALUE', async () => {
    for (const [type, raw] of [
      ['INTEGER', 'many'],
      ['INTEGER', '1.5'],
      ['LONG', '99999999999999999999'],
      ['DOUBLE', 'NaN'],
      ['MONEY', '1,5 USD'],
      ['BOOLEAN', 'yes'],
      ['JSON', '{'],
      ['ARRAY', '{}'],
    ] as const) {
      expect(() => coerce(field(type), raw), `${type} ${raw}`).toThrow(/INVALID_VALUE/);
    }
    const { rt } = await world();
    expect(await cli(rt, ['records', 'create', 'accounts', '--set', 'amount=many', '--output', 'json'])).toBe(2);
    expect(rt.captured.err).toContain('INVALID_VALUE');
    expect(sent(rt).filter((r) => r.startsWith('POST'))).toEqual([]);
  });

  it('a reference becomes a relationship with its target type', async () => {
    const { rt } = await world();
    expect(
      await cli(rt, ['records', 'create', 'accounts', '--set', 'name=A', '--set', 'owner=u-1', '--output', 'json']),
    ).toBe(0);
    const body = bodyOf(rt, 'POST', '/api/accounts') as { data: Record<string, unknown> };
    expect(body.data.attributes).toEqual({ name: 'A' });
    expect(body.data.relationships).toEqual({ owner: { data: { type: 'users', id: 'u-1' } } });
    expect(await cli(rt, ['records', 'create', 'accounts', '--set', 'owner=null'])).toBe(0);
    expect((bodyOf(rt, 'POST', '/api/accounts') as { data: { relationships: unknown } }).data.relationships).toEqual({
      owner: { data: null },
    });
  });

  it('UNKNOWN_FIELD names the nearest fields and sends nothing', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['records', 'create', 'accounts', '--set', 'amout=1', '--output', 'json'])).toBe(2);
    expect(rt.captured.err).toContain('UNKNOWN_FIELD');
    expect(rt.captured.err).toContain('amount');
    expect(sent(rt)).toEqual([
      'GET /api/collection-definitions/accounts?fields%5Bcollection-definitions%5D=name%2Cfields%2CdisplayField%2CreadOnly%2Ckind',
    ]);
  });

  it('a systemMaintained field is FIELD_NOT_WRITABLE', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['records', 'create', 'accounts', '--set', 'code=7'])).toBe(2);
    expect(rt.captured.err).toContain('FIELD_NOT_WRITABLE');
    expect(sent(rt).some((r) => r.startsWith('POST'))).toBe(false);
  });

  it('--data splits attributes and relationships and --set wins', async () => {
    const { rt } = await world();
    const data = JSON.stringify({ name: 'From data', amount: 1, owner: 'u-2' });
    expect(await cli(rt, ['records', 'create', 'accounts', '--data', data, '--set', 'amount=5'])).toBe(0);
    const body = bodyOf(rt, 'POST', '/api/accounts') as { data: Record<string, unknown> };
    expect(body.data.attributes).toEqual({ name: 'From data', amount: 5 });
    expect(body.data.relationships).toEqual({ owner: { data: { type: 'users', id: 'u-2' } } });
    expect(await cli(rt, ['records', 'create', 'accounts', '--data', '{"nope":1}'])).toBe(2);
    expect(rt.captured.err).toContain('UNKNOWN_FIELD');
  });
});
