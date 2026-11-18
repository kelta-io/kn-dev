import { describe, expect, it } from 'vitest';

import { configRequests, configWorld } from '../../testing/config.ts';
import { cli } from '../../testing/seed.ts';

const PICKLIST = 'global-picklists';

describe('kelta config <type> delete (kn-dev spec p5/20 C15)', () => {
  it('one request for several keys', async () => {
    const { rt, config } = await configWorld();
    config.put(PICKLIST, { name: 'a' });
    config.put(PICKLIST, { name: 'b' });
    config.cascades.set(`${PICKLIST}/a`, [{ type: 'fields', key: 'orders.level' }]);
    expect(await cli(rt, ['config', PICKLIST, 'delete', 'a', 'b', '--yes'])).toBe(0);
    expect(config.plans).toEqual([
      {
        deletes: [
          { type: PICKLIST, key: 'a' },
          { type: PICKLIST, key: 'b' },
        ],
      },
    ]);
    expect(config.applies).toHaveLength(1);
    expect(rt.captured.out).toContain(`delete ${PICKLIST} a  destructive  cascade: fields orders.level`);
    expect(rt.captured.out).toContain('applied: delete 2');
    expect(config.items.get(PICKLIST)?.size).toBe(0);
  });

  it('a missing key plans nothing', async () => {
    const { rt, config } = await configWorld();
    config.put(PICKLIST, { name: 'a' });
    expect(await cli(rt, ['config', PICKLIST, 'delete', 'a', 'absent', '--yes'])).toBe(4);
    expect(rt.captured.err).toContain('CONFIG_ITEM_NOT_FOUND');
    expect(configRequests(rt).some((r) => r.startsWith('POST'))).toBe(false);
    expect(await cli(rt, ['config', PICKLIST, 'delete', '--yes'])).toBe(2);
  });
});
