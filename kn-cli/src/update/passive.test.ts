import { readFileSync } from 'node:fs';
import path from 'node:path';

import { describe, expect, it } from 'vitest';

import { DEV, fakeRuntime, json, ORIGIN, RELEASE } from '../testing/fakes.ts';
import { passiveCheck } from './passive.ts';

const NEWER = {
  manifestVersion: 1,
  version: '1.5.0',
  commit: 'b'.repeat(40),
  builtAt: '2026-11-14T10:00:00Z',
  targets: {},
};

function setup(answer: () => Response = () => json(NEWER)) {
  const rt = fakeRuntime({ handler: answer });
  rt.tty.stderr = true;
  return rt;
}

describe('the passive check (spec p5/19 R16, C27)', () => {
  it('once per origin per day, stamped first', async () => {
    const rt = setup();
    await passiveCheck(rt, { origin: ORIGIN, build: RELEASE, updateCheck: undefined });
    expect(rt.captured.err).toContain('serves kelta 1.5.0');
    expect(rt.captured.err.trim().split('\n')).toHaveLength(1);
    const stamp = JSON.parse(readFileSync(path.join(rt.dir, 'update-check.json'), 'utf-8'));
    expect(Object.keys(stamp.origins)).toEqual([ORIGIN]);
    await passiveCheck(rt, { origin: ORIGIN, build: RELEASE, updateCheck: undefined });
    expect(rt.requests).toHaveLength(1);
    await passiveCheck(rt, { origin: 'https://other.example', build: RELEASE, updateCheck: undefined });
    expect(rt.requests).toHaveLength(2);
    rt.setNow(rt.now() + 24 * 3600 * 1000 + 1);
    await passiveCheck(rt, { origin: ORIGIN, build: RELEASE, updateCheck: undefined });
    expect(rt.requests).toHaveLength(3);
    // stamped before the request: a failing request still counts
    const failing = setup(() => {
      throw new TypeError('offline');
    });
    await passiveCheck(failing, { origin: ORIGIN, build: RELEASE, updateCheck: undefined });
    await passiveCheck(failing, { origin: ORIGIN, build: RELEASE, updateCheck: undefined });
    expect(failing.requests).toHaveLength(1);
  });

  it('terminal only', async () => {
    const rt = setup();
    rt.tty.stderr = false;
    await passiveCheck(rt, { origin: ORIGIN, build: RELEASE, updateCheck: undefined });
    expect(rt.requests).toHaveLength(0);
    await passiveCheck(setup(), { origin: ORIGIN, build: DEV, updateCheck: undefined });
  });

  it('KN_UPDATE_CHECK=0 and updateCheck false', async () => {
    const off = fakeRuntime({ handler: () => json(NEWER), env: { KN_UPDATE_CHECK: '0' } });
    off.tty.stderr = true;
    await passiveCheck(off, { origin: ORIGIN, build: RELEASE, updateCheck: undefined });
    expect(off.requests).toHaveLength(0);
    const config = setup();
    await passiveCheck(config, { origin: ORIGIN, build: RELEASE, updateCheck: false });
    expect(config.requests).toHaveLength(0);
  });

  it('silent offline', async () => {
    const rt = setup(() => {
      throw new TypeError('offline');
    });
    await expect(passiveCheck(rt, { origin: ORIGIN, build: RELEASE, updateCheck: undefined })).resolves.toBeUndefined();
    expect(rt.captured.err).toBe('');
    const same = setup(() => json({ ...NEWER, version: RELEASE.version, commit: RELEASE.commit }));
    await passiveCheck(same, { origin: ORIGIN, build: RELEASE, updateCheck: undefined });
    expect(same.captured.err).toBe('');
  });
});
