import { describe, expect, it } from 'vitest';

import { configRequests, configWorld } from '../../testing/config.ts';
import { fakeRuntime } from '../../testing/fakes.ts';
import { cli } from '../../testing/seed.ts';

describe('kelta config <type> <verb> (kn-dev spec p5/20 C11)', () => {
  it('reads the types on every run', async () => {
    const { rt, config } = await configWorld();
    expect(await cli(rt, ['config', 'global-picklists', 'list'])).toBe(0);
    config.types = [...config.types, { name: 'installed-later', naturalKey: ['name'] }];
    config.put('installed-later', { name: 'x' });
    expect(await cli(rt, ['config', 'installed-later', 'list'])).toBe(0);
    expect(configRequests(rt).filter((r) => r === 'GET /api/admin/config/types')).toHaveLength(2);
    config.types = config.types.filter((t) => t.name !== 'installed-later');
    expect(await cli(rt, ['config', 'installed-later', 'list'])).toBe(2);
  });

  it('unknown type sends nothing else', async () => {
    const { rt } = await configWorld();
    expect(await cli(rt, ['config', 'no-such-type', 'apply', '--yes', '--name', 'x'])).toBe(2);
    expect(rt.captured.err).toContain('UNKNOWN_CONFIG_TYPE');
    expect(configRequests(rt)).toEqual(['GET /api/admin/config/types']);
  });

  it('read-only types have no write verbs', async () => {
    const { rt } = await configWorld();
    for (const verb of ['apply', 'delete']) {
      rt.requests.length = 0;
      rt.captured.err = '';
      expect(await cli(rt, ['config', 'field-types', verb, 'STRING', '--yes'])).toBe(2);
      expect(rt.captured.err).toContain('CONFIG_TYPE_READ_ONLY');
      expect(configRequests(rt)).toEqual(['GET /api/admin/config/types']);
    }
    rt.captured.out = '';
    expect(await cli(rt, ['config', 'field-types', '--help'])).toBe(0);
    expect(rt.captured.out).toContain('schema');
    expect(rt.captured.out).not.toContain('apply');
    expect(await cli(rt, ['config', 'global-picklists', 'rename'])).toBe(2);
  });

  it('help without a session says to sign in', async () => {
    const rt = fakeRuntime();
    expect(await cli(rt, ['config', '--help'])).toBe(0);
    expect(rt.captured.out).toContain('apply');
    expect(rt.captured.out).toContain('kelta auth login');
    expect(rt.requests).toEqual([]);
    const { rt: signed } = await configWorld();
    expect(await cli(signed, ['config', '--help'])).toBe(0);
    expect(signed.captured.out).toContain('global-picklists');
  });

  it('a verb has its own help, with the generated flags', async () => {
    const { rt } = await configWorld();
    expect(await cli(rt, ['config', 'global-picklists', 'apply', '--help'])).toBe(0);
    expect(rt.captured.out).toContain('--display-name');
    expect(rt.captured.out).toContain('--allow-destructive');
  });
});
