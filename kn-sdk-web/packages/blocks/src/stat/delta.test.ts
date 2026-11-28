/** kn-protocol's delta vectors (`ui/conformance/stat/delta.json`, kn-dev spec p2/43 R24) against `statDelta`. */
import { describe, expect, it } from 'vitest';
import delta from './conformance/delta.json' with { type: 'json' };
import { type DeltaMode, type GoodDirection, statDelta } from './delta.ts';

interface Case {
  readonly name: string;
  readonly value: unknown;
  readonly compare: unknown;
  readonly mode: string;
  readonly goodDirection: string;
  readonly expected: unknown;
}

describe('statDelta', () => {
  for (const vector of delta.cases as readonly Case[]) {
    it(vector.name, () => {
      expect(
        statDelta(vector.value, vector.compare, vector.mode as DeltaMode, vector.goodDirection as GoodDirection),
      ).toEqual(vector.expected);
    });
  }

  it('undefined and non-finite numbers have no delta; the defaults are percent and up', () => {
    expect(statDelta(undefined, 1)).toBeNull();
    expect(statDelta(Number.NaN, 1)).toBeNull();
    expect(statDelta(1, Number.POSITIVE_INFINITY)).toBeNull();
    expect(statDelta(3, 2)).toMatchObject({ shown: 'percent', tone: 'positive' });
  });
});
