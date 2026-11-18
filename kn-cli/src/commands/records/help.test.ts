import { describe, expect, it } from 'vitest';

import { FakePlatform, fakeRuntime } from '../../testing/fakes.ts';
import { cli, storedRecord } from '../../testing/seed.ts';
import { world } from '../../testing/world.ts';

describe('help comes from the definition (kn-dev spec p5/21 C14)', () => {
  it('help lists writable fields with a session', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['records', 'create', 'accounts', '--help'])).toBe(0);
    expect(rt.captured.out).toContain('Usage: kelta records create');
    expect(rt.captured.out).toMatch(/name\s+STRING, required/);
    expect(rt.captured.out).toMatch(/stage\s+PICKLIST, one of "new"\|"won"/);
    expect(rt.captured.out).toMatch(/owner\s+LOOKUP, reference to users/);
    expect(rt.captured.out).toMatch(/apiKey\s+STRING, secret: --set-stdin/);
    expect(rt.captured.out).not.toMatch(/^\s+code\s/m);
  });

  it('help without a session prints the static help and a hint', async () => {
    const rt = fakeRuntime({ handler: new FakePlatform().handler });
    expect(await cli(rt, ['records', 'update', 'accounts', '--help'])).toBe(0);
    expect(rt.captured.out).toContain('Usage: kelta records update');
    expect(rt.captured.out).toContain('sign in (kelta auth login)');
    expect(rt.requests).toEqual([]);
    expect(await cli(rt, ['records', 'list', '--help'])).toBe(0);
    expect(await cli(rt, ['records', '--help'])).toBe(0);
    expect(rt.captured.out).toContain('Verbs:');
  });

  it('help never refreshes or fails', async () => {
    const { rt, platform } = await world();
    const before = storedRecord(rt);
    rt.setNow(Date.now() + 3_600_000);
    expect(await cli(rt, ['records', 'create', 'accounts', '--help'])).toBe(0);
    expect(rt.captured.out).toContain('sign in (kelta auth login)');
    expect(platform.refreshCount).toBe(0);
    expect(storedRecord(rt)).toEqual(before);
    rt.setNow(Date.now());
    expect(await cli(rt, ['records', 'create', 'nothing', '--help'])).toBe(0);
    expect(rt.captured.out).toContain('sign in (kelta auth login)');
  });
});
