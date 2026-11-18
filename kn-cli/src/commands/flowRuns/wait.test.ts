import { describe, expect, it } from 'vitest';

import { cli } from '../../testing/seed.ts';
import { errorOf, world } from '../../testing/world.ts';
import { delayAfter } from './wait.ts';

async function waiting(script: string[]) {
  const w = await world();
  w.fake.flows.push({ id: 'f1', name: 'job' });
  w.fake.statusScript = script;
  return w;
}

function polls(rt: { requests: Array<{ method: string; url: string }> }): number {
  return rt.requests.filter((r) => r.method === 'GET' && /\/api\/flow-runs\/[^/?]+\?/.test(r.url)).length;
}

describe('flow-runs --wait (kn-dev spec p5/21 C18, R9)', () => {
  it('backs off from 1 s to 5 s', async () => {
    expect([null, 1000, 2000, 4000, 5000].map(delayAfter)).toEqual([1000, 2000, 4000, 5000, 5000]);
    const { rt } = await waiting(['RUNNING', 'RUNNING', 'RUNNING', 'RUNNING', 'SUCCEEDED']);
    const start = rt.now();
    expect(await cli(rt, ['flow-runs', 'start', 'job', '--wait'])).toBe(0);
    expect(rt.now() - start).toBe(1000 + 2000 + 4000 + 5000 + 5000);
  });

  it('SUCCEEDED exits 0 with output', async () => {
    const { rt } = await waiting(['RUNNING', 'SUCCEEDED']);
    expect(await cli(rt, ['flow-runs', 'start', 'job', '--wait', '--output', 'json'])).toBe(0);
    const doc = JSON.parse(rt.captured.out) as { data: { attributes: Record<string, unknown> } };
    expect(doc.data.attributes.status).toBe('SUCCEEDED');
    expect(doc.data.attributes.output).toEqual({ ok: 'passed' });
    const query = new URL(rt.requests.at(-1)?.url ?? '').searchParams;
    expect(query.get('fields[flow-runs]')).toBe('status,output,error,waiting,finishedAt');
  });

  it('FAILED is FLOW_RUN_FAILED with the run id', async () => {
    const { rt, fake } = await waiting(['FAILED']);
    expect(await cli(rt, ['flow-runs', 'start', 'job', '--wait', '--output', 'json'])).toBe(1);
    const runId = [...fake.runs.keys()][0];
    expect(errorOf(rt)).toMatchObject({ code: 'FLOW_RUN_FAILED', meta: { runId } });
    expect(JSON.parse(rt.captured.out).data.attributes.error).toEqual({ error: 'Acc.Boom' });
  });

  it('CANCELLED is FLOW_RUN_CANCELLED', async () => {
    const { rt } = await waiting(['CANCELLED']);
    expect(await cli(rt, ['flow-runs', 'start', 'job', '--wait', '--output', 'json'])).toBe(1);
    expect(errorOf(rt).code).toBe('FLOW_RUN_CANCELLED');
  });

  it('WAITING keeps waiting and shows the wait', async () => {
    const { rt } = await waiting(['WAITING', 'WAITING', 'SUCCEEDED']);
    expect(await cli(rt, ['flow-runs', 'start', 'job', '--wait'])).toBe(0);
    expect(polls(rt)).toBe(3);
    expect(rt.captured.err.match(/waiting: \{"kind":"timer"\}/g)).toHaveLength(1);
  });

  it('--timeout is WAIT_TIMEOUT and names the run', async () => {
    const { rt, fake } = await waiting(['RUNNING']);
    const start = rt.now();
    expect(await cli(rt, ['flow-runs', 'start', 'job', '--wait', '--timeout', '10', '--output', 'json'])).toBe(1);
    const runId = [...fake.runs.keys()][0] as string;
    expect(errorOf(rt)).toMatchObject({ code: 'WAIT_TIMEOUT', meta: { runId } });
    expect(errorOf(rt).detail).toContain(runId);
    expect(rt.now() - start).toBe(10_000);
    expect(await cli(rt, ['flow-runs', 'start', 'job', '--wait', '--timeout', '0'])).toBe(2);
  });

  it('SIGINT stops polling only', async () => {
    const { rt, fake } = await waiting(['RUNNING']);
    const sleep = rt.sleep;
    let calls = 0;
    rt.sleep = async (ms) => {
      calls += 1;
      if (calls === 2) rt.interrupt();
      await sleep(ms);
    };
    expect(await cli(rt, ['flow-runs', 'start', 'job', '--wait', '--output', 'json'])).toBe(1);
    expect(errorOf(rt).code).toBe('WAIT_INTERRUPTED');
    expect(polls(rt)).toBe(1);
    expect(rt.requests.some((r) => r.method === 'PATCH')).toBe(false);
    expect([...fake.runs.values()][0]?.attributes.status).toBe('RUNNING');
    expect(rt.interrupts).toEqual([]);
  });
});
