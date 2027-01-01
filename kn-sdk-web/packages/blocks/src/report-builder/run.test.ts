import { describe, expect, it, vi } from 'vitest';
import { checkedOf, FakeTimers, resultOf, START, settle } from '../testing/reportBuilder.ts';
import { changeDataset } from './model.ts';
import { CHECK_AFTER_MS, type RunPort, Runs, SLOW_MS } from './run.ts';
import type { Report, Result } from './types.ts';

function open(change: Partial<RunPort> = {}) {
  const timers = new FakeTimers();
  const check = vi.fn<RunPort['check']>(change.check ?? (async (definition) => checkedOf(definition)));
  const preview = vi.fn<RunPort['preview']>(
    change.preview ?? (async (definition, dataset) => resultOf(definition, dataset)),
  );
  const runs = new Runs({ check, preview }, timers, () => undefined);
  return { timers, check, preview, runs };
}

const titled = (title: string): Report => changeDataset(START, 'orders', { title });
const sorted = (dir: string): Report => changeDataset(START, 'orders', { sort: [{ by: 'region', dir }] });

describe('checks and runs (R18)', () => {
  it('check at once, run the open data set, and check again 400 ms after the last change', async () => {
    const { timers, check, preview, runs } = open();
    runs.edited(START);
    runs.show('orders');
    await settle();
    expect(check).toHaveBeenCalledTimes(1);
    expect(preview).toHaveBeenCalledTimes(1);
    expect(runs.state).toMatchObject({ current: true, running: false, checking: false });

    runs.edited(sorted('asc'));
    await timers.pass(CHECK_AFTER_MS - 1);
    runs.edited(sorted('desc'));
    await timers.pass(CHECK_AFTER_MS - 1);
    expect(check).toHaveBeenCalledTimes(1);
    expect(runs.state.current).toBe(false);
    await timers.pass(1);
    expect(check).toHaveBeenCalledTimes(2);
    expect(preview).toHaveBeenCalledTimes(2);
    expect(runs.state.current).toBe(true);
  });

  it('drop the answers of what changed meanwhile', async () => {
    const answers: ((result: Result) => void)[] = [];
    const { timers, preview, runs } = open({
      preview: () => new Promise((resolve) => answers.push(resolve)),
    });
    runs.edited(START);
    runs.show('orders');
    await settle();
    runs.edited(sorted('asc'));
    await timers.pass(CHECK_AFTER_MS);
    expect(preview).toHaveBeenCalledTimes(2);
    expect(preview.mock.calls[0]?.[2].aborted).toBe(true);
    answers[0]?.(resultOf(START, 'orders'));
    await settle();
    expect(runs.state.figures).toBeNull();
    answers[1]?.(resultOf(START, 'orders'));
    await settle();
    expect(runs.state).toMatchObject({ current: true, running: false });
  });

  it('do not run what has a problem, and keep the last figures', async () => {
    const { timers, preview, runs } = open({
      check: async (definition) => checkedOf(definition, { valid: definition === START }),
    });
    runs.edited(START);
    runs.show('orders');
    await settle();
    runs.edited(sorted('asc'));
    await timers.pass(CHECK_AFTER_MS);
    expect(preview).toHaveBeenCalledTimes(1);
    expect(runs.state.figures).not.toBeNull();
    expect(runs.state.current).toBe(false);
  });

  it('wait for the button once a run was slow, and go on by themselves after a quick one', async () => {
    let wait = true;
    const answers: (() => void)[] = [];
    const { timers, preview, runs } = open({
      preview: (definition, dataset) =>
        wait
          ? new Promise((resolve) => answers.push(() => resolve(resultOf(definition, dataset))))
          : Promise.resolve(resultOf(definition, dataset)),
    });
    runs.edited(START);
    runs.show('orders');
    await settle();
    await timers.pass(SLOW_MS + 1);
    expect(runs.state.manual).toBe(true);
    answers[0]?.();
    await settle();
    expect(runs.state).toMatchObject({ manual: true, current: true });
    runs.edited(sorted('asc'));
    await timers.pass(CHECK_AFTER_MS);
    expect(preview).toHaveBeenCalledTimes(1);
    wait = false;
    runs.runNow();
    await settle();
    expect(runs.state).toMatchObject({ manual: false, current: true });
    runs.edited(sorted('desc'));
    await timers.pass(CHECK_AFTER_MS);
    expect(preview).toHaveBeenCalledTimes(3);
  });

  it('say what failed, and try again with the next change', async () => {
    let fails = true;
    const { timers, runs } = open({
      check: async (definition) => {
        if (fails) throw new Error('offline');
        return checkedOf(definition);
      },
    });
    runs.edited(START);
    runs.show('orders');
    await settle();
    expect(runs.state.failure).toEqual(new Error('offline'));
    fails = false;
    runs.edited(titled('Again'));
    await timers.pass(CHECK_AFTER_MS);
    expect(runs.state).toMatchObject({ failure: null, current: true });
  });

  it('run nothing on the page screen, and nothing after closing', async () => {
    const { timers, check, preview, runs } = open();
    runs.edited(START);
    await settle();
    expect(preview).not.toHaveBeenCalled();
    runs.edited(titled('x'));
    runs.close();
    await timers.pass(CHECK_AFTER_MS);
    expect(check).toHaveBeenCalledTimes(1);
  });
});
