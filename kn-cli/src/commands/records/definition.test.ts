import { describe, expect, it } from 'vitest';

import { cli } from '../../testing/seed.ts';
import { clear, sent, world } from '../../testing/world.ts';

describe('the definition types the command (kn-dev spec p5/21 C9)', () => {
  it('one definition read per run, no cache', async () => {
    const { rt } = await world();
    for (let i = 0; i < 2; i += 1) {
      clear(rt);
      expect(await cli(rt, ['records', 'list', 'accounts'])).toBe(0);
      expect(sent(rt).filter((r) => r.includes('collection-definitions'))).toHaveLength(1);
    }
  });

  it('an unknown collection is exit 4', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['records', 'list', 'nothing', '--output', 'json'])).toBe(4);
    expect(rt.captured.out).toBe('');
    expect(sent(rt).some((r) => r.startsWith('GET /api/nothing'))).toBe(false);
  });
});
