import { describe, expect, it } from 'vitest';

import { configWorld, DEFAULT_TYPES } from '../../testing/config.ts';
import { cli } from '../../testing/seed.ts';

describe('kelta config (kn-dev spec p5/20 C10)', () => {
  it('prints each type', async () => {
    const { rt } = await configWorld();
    expect(await cli(rt, ['config'])).toBe(0);
    const lines = rt.captured.out.trim().split('\n');
    expect(lines).toEqual([
      'global-picklists\tglobal-picklists\tcore\twritable\tname',
      'field-types\tfield-types\tcore\tread-only\tkey',
      'list\tlist\tcore\twritable\tname',
    ]);
  });

  it('json is the array', async () => {
    const { rt } = await configWorld();
    expect(await cli(rt, ['config', '--output', 'json'])).toBe(0);
    const rows = JSON.parse(rt.captured.out) as Array<Record<string, unknown>>;
    expect(rows.map((r) => r.name)).toEqual(DEFAULT_TYPES.map((t) => t.name));
    expect(rows[1]).toEqual({
      name: 'field-types',
      displayName: 'field-types',
      package: 'core',
      readOnly: true,
      naturalKey: 'key',
    });
  });

  it('a type named like a verb or `types` is still a type', async () => {
    const { rt, config } = await configWorld([
      ...DEFAULT_TYPES,
      { name: 'types', naturalKey: ['name'], schema: { type: 'object' } },
    ]);
    config.put('list', { name: 'one' });
    config.put('types', { name: 'two' });
    expect(await cli(rt, ['config', 'list', 'list'])).toBe(0);
    expect(rt.captured.out).toContain('one');
    rt.captured.out = '';
    expect(await cli(rt, ['config', 'types', 'list'])).toBe(0);
    expect(rt.captured.out).toContain('two');
  });

  it('needs a session', async () => {
    const { fakeRuntime } = await import('../../testing/fakes.ts');
    const rt = fakeRuntime();
    expect(await cli(rt, ['config'])).toBe(3);
    expect(rt.captured.err).toContain('AUTH_REQUIRED');
    expect(rt.requests).toEqual([]);
  });
});
