import { describe, expect, it, vi } from 'vitest';
import type { ManifestChange } from '../boot/loads.ts';
import { ManualClock } from '../testing/realtime.ts';
import { ManifestWatcher, recheckMs } from './manifest.ts';

const change = (version: string): ManifestChange => ({ version }) as ManifestChange;

function setup(read: (known: string) => Promise<ManifestChange | null>) {
  const clock = new ManualClock();
  const apply = vi.fn();
  const reader = vi.fn(read);
  const watcher = new ManifestWatcher({
    version: 'v1',
    read: reader,
    apply,
    recheckMs: () => 60_000,
    setTimeout: clock.setTimeout,
    clearTimeout: clock.clearTimeout,
    random: () => 0.5,
  });
  watcher.start();
  return { clock, apply, reader, watcher };
}

const flush = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 0));

describe('router/manifest', () => {
  it('an unchanged version does nothing', async () => {
    const { apply, reader, watcher } = setup(async () => null);
    await watcher.check();
    expect(reader).toHaveBeenCalledWith('v1');
    expect(apply).not.toHaveBeenCalled();
  });

  it('a changed version is applied and becomes the known one', async () => {
    const { apply, reader, watcher } = setup(async () => change('v2'));
    await watcher.check();
    expect(apply).toHaveBeenCalledTimes(1);
    await watcher.check();
    expect(reader).toHaveBeenLastCalledWith('v2');
  });

  it('reads are single-flight, and a trigger during a read reads once more', async () => {
    const answers: Array<(value: null) => void> = [];
    const { reader, watcher } = setup(() => new Promise((resolve) => answers.push(resolve)));
    const first = watcher.check();
    watcher.stale();
    watcher.stale();
    expect(reader).toHaveBeenCalledTimes(1);
    answers[0]?.(null);
    await flush();
    expect(reader).toHaveBeenCalledTimes(2);
    answers[1]?.(null);
    await first;
    expect(reader).toHaveBeenCalledTimes(2);
  });

  it('manifest_recheck_failure_keeps_the_table', async () => {
    let failing = true;
    const { apply, clock, reader, watcher } = setup(async () => {
      if (failing) {
        throw Object.assign(new Error('down'), { status: 503 });
      }
      return change('v2');
    });
    watcher.connection(true);
    await watcher.check();
    expect(apply).not.toHaveBeenCalled();

    // Full jitter under a ceiling that doubles: 1 s, then 2 s, at `random` 0.5.
    expect(clock.pending()).toEqual([500]);
    clock.advance(500);
    await flush();
    expect(reader).toHaveBeenCalledTimes(2);
    expect(clock.pending()).toEqual([1000]);

    failing = false;
    clock.advance(1000);
    await flush();
    expect(apply).toHaveBeenCalledTimes(1);
    expect(clock.pending()).toEqual([]);
  });

  it('a 401 is left to the session: no retry, no loop', async () => {
    const { clock, watcher } = setup(async () => {
      throw Object.assign(new Error('gone'), { status: 401 });
    });
    watcher.connection(true);
    await watcher.check();
    expect(clock.pending()).toEqual([]);
  });

  it('the timer runs while the socket is down or the setup host is mounted', async () => {
    const { clock, reader, watcher } = setup(async () => null);
    expect(clock.pending()).toEqual([60_000]);
    watcher.connection(true);
    expect(clock.pending()).toEqual([]);
    watcher.setupHost(true);
    expect(clock.pending()).toEqual([60_000]);
    clock.advance(60_000);
    await flush();
    expect(reader).toHaveBeenCalledTimes(1);
    expect(clock.pending()).toEqual([60_000]);
    watcher.setupHost(false);
    expect(clock.pending()).toEqual([]);
  });

  it('while the setup host is mounted the interval stops at 300 seconds (kn-dev spec p2/41 R11)', () => {
    const clock = new ManualClock();
    const watcher = new ManifestWatcher({
      version: 'v1',
      read: async () => null,
      apply: vi.fn(),
      recheckMs: () => 3_600_000,
      setTimeout: clock.setTimeout,
      clearTimeout: clock.clearTimeout,
      random: () => 0.5,
    });
    watcher.start();
    expect(clock.pending()).toEqual([3_600_000]);
    watcher.setupHost(true);
    expect(clock.pending()).toEqual([300_000]);
    watcher.setupHost(false);
    expect(clock.pending()).toEqual([3_600_000]);
  });

  it('stop ends the timers, and nothing reads after it', async () => {
    const { clock, reader, watcher } = setup(async () => null);
    watcher.stop();
    expect(clock.pending()).toEqual([]);
    await watcher.check();
    expect(reader).not.toHaveBeenCalled();
  });

  it('the recheck setting keeps to its bounds', () => {
    expect(recheckMs({ 'ui.manifest.recheck-seconds': 5 })).toBe(5_000);
    expect(recheckMs({ 'ui.manifest.recheck-seconds': 4 })).toBe(60_000);
    expect(recheckMs({ 'ui.manifest.recheck-seconds': '30' })).toBe(60_000);
    expect(recheckMs({})).toBe(60_000);
  });
});
