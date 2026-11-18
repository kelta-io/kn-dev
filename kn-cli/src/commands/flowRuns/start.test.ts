import { describe, expect, it } from 'vitest';

import { cli } from '../../testing/seed.ts';
import { bodyOf, sent, world } from '../../testing/world.ts';

const FLOW_ID = '11111111-0000-4000-8000-000000000001';

async function flows() {
  const w = await world();
  w.fake.flows.push({
    id: FLOW_ID,
    name: 'onboard',
    inputSchema: { type: 'object', properties: { n: { type: 'integer' } } },
  });
  return w;
}

describe('flow-runs start (kn-dev spec p5/21 C15, C17)', () => {
  it('a name resolves to the flow id', async () => {
    const { rt } = await flows();
    expect(await cli(rt, ['flow-runs', 'start', 'onboard', '--output', 'json'])).toBe(0);
    expect(sent(rt)[0]).toBe(
      'GET /api/flows?filter%5Bname%5D%5Beq%5D=onboard&fields%5Bflows%5D=name%2Cactive%2CinputSchema%2Ctrigger',
    );
    const body = bodyOf(rt, 'POST', '/api/flow-runs') as { data: Record<string, unknown> };
    expect(body.data).toEqual({
      type: 'flow-runs',
      attributes: { input: {} },
      relationships: { flow: { data: { type: 'flows', id: FLOW_ID } } },
    });
    expect(await cli(rt, ['flow-runs', 'start', FLOW_ID])).toBe(0);
    expect(sent(rt).some((r) => r.startsWith(`GET /api/flows/${FLOW_ID}?`))).toBe(true);
    expect(rt.captured.out).toMatch(/started run \S+ \(QUEUED\)/);
  });

  it('an unknown flow is FLOW_NOT_FOUND', async () => {
    const { rt } = await flows();
    expect(await cli(rt, ['flow-runs', 'start', 'nothing', '--output', 'json'])).toBe(4);
    expect(rt.captured.err).toContain('FLOW_NOT_FOUND');
    expect(sent(rt).some((r) => r.startsWith('POST'))).toBe(false);
  });

  it('--test sends test: true', async () => {
    const { rt } = await flows();
    expect(await cli(rt, ['flow-runs', 'start', 'onboard', '--test'])).toBe(0);
    expect((bodyOf(rt, 'POST', '/api/flow-runs') as { data: { attributes: unknown } }).data.attributes).toEqual({
      input: {},
      test: true,
    });
  });

  it('--record sends the record relationship', async () => {
    const { rt } = await flows();
    expect(await cli(rt, ['flow-runs', 'start', 'onboard', '--record', 'accounts:a-1'])).toBe(0);
    expect(
      (bodyOf(rt, 'POST', '/api/flow-runs') as { data: { relationships: Record<string, unknown> } }).data.relationships
        .record,
    ).toEqual({ data: { type: 'accounts', id: 'a-1' } });
  });

  it('a malformed --record is exit 2', async () => {
    const { rt } = await flows();
    for (const bad of ['accounts', ':a', 'accounts:', 'a/b:1']) {
      expect(await cli(rt, ['flow-runs', 'start', 'onboard', '--record', bad]), bad).toBe(2);
    }
    expect(rt.requests).toEqual([]);
  });
});
