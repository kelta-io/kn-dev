import { describe, expect, it } from 'vitest';

import { configWorld } from '../../testing/config.ts';
import { cli } from '../../testing/seed.ts';

const PICKLIST = 'global-picklists';

describe('the output of a write (kn-dev spec p5/20 C20)', () => {
  it('text and json for applied, unchanged and planned', async () => {
    const { rt, config } = await configWorld();
    const run = async (mode: string, extra: string[]) => {
      rt.captured.out = '';
      expect(await cli(rt, ['config', PICKLIST, 'apply', '--name', 'p', ...extra, '--output', mode])).toBe(0);
      return rt.captured.out;
    };
    expect(await run('text', ['--dry-run'])).toBe(`create ${PICKLIST} p\nplanned\n`);
    const planned = JSON.parse(await run('json', ['--dry-run']));
    expect(planned.outcome).toBe('planned');
    expect(planned.apply).toBeNull();
    expect(planned.plan.steps[0].changes).toEqual([{ pointer: '' }]);
    const shown = JSON.parse(await run('json', ['--dry-run', '--show-values']));
    expect(shown.plan.steps[0].changes).toEqual([{ pointer: '', after: { name: 'p' } }]);
    expect(await run('text', ['--dry-run', '--show-values'])).toBe(
      `create ${PICKLIST} p\n    : (none) => {"name":"p"}\nplanned\n`,
    );

    const applied = JSON.parse(await run('json', ['--yes']));
    expect(applied.outcome).toBe('applied');
    expect(applied.apply).toEqual({ outcome: 'applied', planDigest: applied.plan.digest });
    expect(config.items.get(PICKLIST)?.has('p')).toBe(true);

    const unchanged = JSON.parse(await run('json', ['--yes']));
    expect(unchanged).toMatchObject({ outcome: 'unchanged', apply: null, plan: { empty: true } });
    expect(await run('text', ['--yes'])).toBe('unchanged\n');

    rt.captured.out = '';
    expect(await cli(rt, ['config', PICKLIST, 'apply', 'p', '--display-name', 'P', '--yes'])).toBe(0);
    expect(rt.captured.out).toBe(`update ${PICKLIST} p\napplied: update 1\n`);
  });
});
