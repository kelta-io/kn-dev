import { existsSync, mkdirSync, utimesSync, writeFileSync } from 'node:fs';
import path from 'node:path';

import { describe, expect, it } from 'vitest';

import { TOKEN_REQUEST_TIMEOUT_MS } from '../auth/oauth.ts';
import { FakePlatform, fakeRuntime } from '../testing/fakes.ts';
import { browserLogin, cli, configOf, storedRecord } from '../testing/seed.ts';
import { acquireLock, LOCK_WAIT_MS } from './lock.ts';

const ID = '0f8e2b0a-1111-4222-8333-444455556666';

function lockFile(dir: string): string {
  return path.join(dir, 'locks', `${ID}.lock`);
}

function plant(dir: string, owner: object, ageMs = 0): void {
  mkdirSync(path.join(dir, 'locks'), { recursive: true, mode: 0o700 });
  writeFileSync(lockFile(dir), JSON.stringify(owner), { mode: 0o600 });
  const at = (Date.now() - ageMs) / 1000;
  utimesSync(lockFile(dir), at, at);
}

describe('the refresh lock (spec p5/19 C16)', () => {
  it("a second refresher waits and reuses the first's record", async () => {
    const platform = new FakePlatform();
    const rt = fakeRuntime({
      handler: platform.handler,
      env: { KN_CREDENTIAL_STORE: 'file', KN_CLI_REFRESH_SKEW_SECONDS: '3600' },
    });
    expect(await browserLogin(rt)).toBe(0);
    // Two due commands at once in one process: they share the lock file; the second finds the
    // record changed after the lock and uses it.
    const [a, b] = await Promise.all([cli(rt, ['api', 'GET', '/api/me']), cli(rt, ['api', 'GET', '/api/me'])]);
    expect([a, b]).toEqual([0, 0]);
    expect(platform.refreshCount).toBe(1);
    for (const family of platform.families.values()) expect(family.live).toBe(true);
  });

  it('two profiles refresh in parallel and both records survive', async () => {
    const platform = new FakePlatform();
    const rt = fakeRuntime({
      handler: platform.handler,
      env: { KN_CREDENTIAL_STORE: 'file', KN_CLI_REFRESH_SKEW_SECONDS: '3600' },
    });
    expect(await browserLogin(rt)).toBe(0);
    expect(await browserLogin(rt, ['--profile', 'second'])).toBe(0);
    const [a, b] = await Promise.all([
      cli(rt, ['api', 'GET', '/api/me', '--profile', 'acme']),
      cli(rt, ['api', 'GET', '/api/me', '--profile', 'second']),
    ]);
    expect([a, b]).toEqual([0, 0]);
    expect(platform.refreshCount).toBe(2);
    const config = configOf(rt);
    expect(Object.keys(config.profiles).sort()).toEqual(['acme', 'second']);
    expect(await cli(rt, ['api', 'GET', '/api/me', '--profile', 'acme'])).toBe(0);
    expect(await cli(rt, ['api', 'GET', '/api/me', '--profile', 'second'])).toBe(0);
    expect(storedRecord(rt)).not.toBeNull();
  });

  it('a stale or dead lock is taken over atomically by one waiter', async () => {
    const rt = fakeRuntime();
    mkdirSync(rt.dir, { recursive: true, mode: 0o700 });
    plant(rt.dir, { host: 'other-host', pid: 1, startedAt: 1 }, 31_000);
    const held = await acquireLock(rt, ID);
    expect(JSON.parse(String(await import('node:fs').then((fs) => fs.readFileSync(lockFile(rt.dir)))))).toMatchObject({
      pid: 4242,
    });
    held.release();
    expect(existsSync(lockFile(rt.dir))).toBe(false);
    // A dead pid on this host is stale at once
    plant(rt.dir, { host: 'test-host', pid: 999_999, startedAt: 1 });
    const dead = { ...rt, process: { ...rt.process, pidAlive: (pid: number) => pid !== 999_999 } };
    const taken = await acquireLock(dead, ID);
    taken.release();
    // Two waiters on one stale lock: exactly one holds it at a time
    plant(rt.dir, { host: 'other-host', pid: 1, startedAt: 1 }, 31_000);
    const first = { ...rt, process: { ...rt.process, pid: 1001 } };
    const second = { ...rt, process: { ...rt.process, pid: 1002 } };
    const results = await Promise.allSettled([
      acquireLock(first, ID, { waitMs: 300 }).then(() => 1001),
      acquireLock(second, ID, { waitMs: 300 }).then(() => 1002),
    ]);
    const winners = results
      .filter((r) => r.status === 'fulfilled')
      .map((r) => (r as PromiseFulfilledResult<number>).value);
    expect(winners).toHaveLength(1);
    const winner = winners[0];
    const holder = JSON.parse(String(await import('node:fs').then((fs) => fs.readFileSync(lockFile(rt.dir))))) as {
      pid: number;
    };
    expect(holder.pid).toBe(winner);
  });

  it("another host's lock is live until stale", async () => {
    const rt = fakeRuntime();
    mkdirSync(rt.dir, { recursive: true, mode: 0o700 });
    plant(rt.dir, { host: 'other-host', pid: 1, startedAt: 1 }, 1_000);
    const notAlive = { ...rt, process: { ...rt.process, pidAlive: () => false } };
    await expect(acquireLock(notAlive, ID, { waitMs: 500 })).rejects.toMatchObject({ code: 'PROFILE_BUSY' });
  });

  it("the token request's deadline is 10 s", () => {
    expect(TOKEN_REQUEST_TIMEOUT_MS).toBe(10_000);
    expect(TOKEN_REQUEST_TIMEOUT_MS).toBeLessThan(30_000);
  });

  it('PROFILE_BUSY after 30 s', async () => {
    const rt = fakeRuntime();
    mkdirSync(rt.dir, { recursive: true, mode: 0o700 });
    plant(rt.dir, { host: 'test-host', pid: 4243, startedAt: 1 });
    const started = rt.now();
    await expect(acquireLock(rt, ID, { staleMs: Number.MAX_SAFE_INTEGER })).rejects.toMatchObject({
      code: 'PROFILE_BUSY',
      exitCode: 1,
    });
    expect(rt.now() - started).toBeGreaterThanOrEqual(LOCK_WAIT_MS);
    expect(LOCK_WAIT_MS).toBe(30_000);
  });
});
