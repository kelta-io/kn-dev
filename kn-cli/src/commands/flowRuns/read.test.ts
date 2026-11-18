import { describe, expect, it } from 'vitest';

import { cli } from '../../testing/seed.ts';
import { bodyOf, sent, world } from '../../testing/world.ts';

async function withRun(status = 'WAITING') {
  const w = await world();
  w.fake.flows.push({ id: 'f1', name: 'job' });
  w.fake.runs.set('run-1', { attributes: { status, queuedAt: '2026-11-01T00:00:00Z' }, relationships: {} });
  return w;
}

describe('flow-runs list, get, cancel, retry (kn-dev spec p5/21 C19, R10–R13)', () => {
  it('list filters by flow, status and test, newest first', async () => {
    const { rt } = await withRun();
    expect(await cli(rt, ['flow-runs', 'list', '--flow', 'job', '--status', 'WAITING', '--test'])).toBe(0);
    const q = new URLSearchParams(sent(rt).at(-1)?.split('?')[1]);
    expect(q.get('filter[flow]')).toBe('f1');
    expect(q.get('filter[status]')).toBe('WAITING');
    expect(q.get('filter[test]')).toBe('true');
    expect(q.get('sort')).toBe('-queuedAt');
    expect(rt.captured.out).toContain('run-1\tWAITING');
  });

  it('get --steps reads every page', async () => {
    const { rt, fake } = await withRun();
    fake.pageSize = 1;
    fake.steps.push({ stateName: 'Start', status: 'SUCCEEDED' }, { stateName: 'Wait', status: 'WAITING' });
    expect(await cli(rt, ['flow-runs', 'get', 'run-1', '--steps'])).toBe(0);
    expect(rt.captured.out).toContain('  Start\tSUCCEEDED');
    expect(rt.captured.out).toContain('  Wait\tWAITING');
    expect(sent(rt).filter((r) => r.includes('/steps'))).toHaveLength(2);
    expect(await cli(rt, ['flow-runs', 'get', 'run-1', '--steps', '--output', 'json'])).toBe(0);
    expect(JSON.parse(rt.captured.out.slice(rt.captured.out.indexOf('{'))).included).toHaveLength(2);
  });

  it('cancel is dangerous and patches CANCELLED', async () => {
    const { rt } = await withRun();
    expect(await cli(rt, ['flow-runs', 'cancel', 'run-1'])).toBe(2);
    expect(rt.requests).toEqual([]);
    expect(await cli(rt, ['flow-runs', 'cancel', 'run-1', '--yes'])).toBe(0);
    expect(bodyOf(rt, 'PATCH', '/api/flow-runs/run-1')).toEqual({
      data: { type: 'flow-runs', id: 'run-1', attributes: { status: 'CANCELLED' } },
    });
  });

  it('FLOW_RUN_FINAL is exit 5', async () => {
    const { rt } = await withRun('SUCCEEDED');
    expect(await cli(rt, ['flow-runs', 'cancel', 'run-1', '--yes'])).toBe(5);
    expect(rt.captured.err).toContain('FLOW_RUN_FINAL');
  });

  it('retry posts retryOf with the mode', async () => {
    const { rt } = await withRun('FAILED');
    expect(await cli(rt, ['flow-runs', 'retry', 'run-1', '--mode', 'from-failure'])).toBe(0);
    expect(bodyOf(rt, 'POST', '/api/flow-runs')).toEqual({
      data: {
        type: 'flow-runs',
        attributes: { mode: 'from-failure' },
        relationships: { retryOf: { data: { type: 'flow-runs', id: 'run-1' } } },
      },
    });
    expect(await cli(rt, ['flow-runs', 'retry', 'run-1'])).toBe(0);
    expect((bodyOf(rt, 'POST', '/api/flow-runs') as { data: { attributes: unknown } }).data.attributes).toEqual({
      mode: 'full',
    });
    expect(await cli(rt, ['flow-runs', 'retry', 'run-1', '--mode', 'half'])).toBe(2);
  });

  it('retry --wait', async () => {
    const { rt, fake } = await withRun('FAILED');
    fake.statusScript = ['RUNNING', 'SUCCEEDED'];
    expect(await cli(rt, ['flow-runs', 'retry', 'run-1', '--wait', '--output', 'json'])).toBe(0);
    expect(JSON.parse(rt.captured.out).data.attributes.status).toBe('SUCCEEDED');
  });
});
