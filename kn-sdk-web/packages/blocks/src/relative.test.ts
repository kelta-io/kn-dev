import { describe, expect, it } from 'vitest';
import { type Bound, bind, type FieldKind, isTagged, isToken, problem } from './relative.ts';
import binding from './relative-value/binding.json' with { type: 'json' };
import tokens from './relative-value/tokens.json' with { type: 'json' };

const KINDS: Readonly<Record<string, FieldKind>> = {
  DATE: 'date',
  DATETIME: 'datetime',
  USER: 'user',
  ORG_NODE: 'orgNode',
  ORG_NODE_ID: 'orgNodeId',
  ID: 'id',
};
const kindOf = (field: string): FieldKind => KINDS[field] ?? 'other';

describe('relative-value/tokens.json (kn-dev spec p8/18 R10, R11)', () => {
  it('holds the cases', () => {
    expect(tokens.cases.length).toBeGreaterThan(20);
  });
  it.each(tokens.cases)('$name', (item) => {
    const found = problem(item.value, kindOf(item.field), item.op);
    expect(found === null).toBe(item.valid);
  });
});

describe('relative-value/binding.json (kn-dev spec p8/18 R15)', () => {
  it.each(binding.cases)('$name', (item) => {
    const expected: Bound =
      typeof item.expect === 'string'
        ? { value: item.expect }
        : 'nothing' in item.expect
          ? { nothing: true }
          : { invalid: true };
    const orgNodeId = 'orgNodeId' in item ? (item.orgNodeId as string | null) : null;
    expect(bind(item.value, kindOf(item.field), item.now, item.timeZone, item.userId, orgNodeId)).toEqual(expected);
  });
});

describe('token shapes', () => {
  it('is a token only with one member and the tag’s own value type', () => {
    expect(isToken({ $user: 'id' })).toBe(true);
    expect(isToken({ $user: 'email' })).toBe(false);
    expect(isToken({ $user: 'orgNode' })).toBe(true);
    expect(isToken({ $today: 'soon' })).toBe(true);
    expect(isToken({ $now: 3 })).toBe(false);
    expect(isToken({ $state: 'x' })).toBe(false);
    expect(isToken({ $today: 'P0D', other: 1 })).toBe(false);
    expect(isToken('$today')).toBe(false);
  });
  it('is tagged whatever the tag holds', () => {
    expect(isTagged({ $today: 14 })).toBe(true);
    expect(isTagged({ $route: 'id' })).toBe(false);
    expect(isTagged(['$today'])).toBe(false);
  });
});
