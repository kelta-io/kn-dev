// The view runtime's adapters the shell installs (kn-dev spec p3/12 C13).
import { FLOW_LAUNCH, FLOW_LAUNCH_PROMPT } from '@kn/blocks/view-runtime';
import { describe, expect, it, vi } from 'vitest';
import { fakeApi, jsonApi, list } from '../testing/shell.tsx';
import { VIEW_ADAPTERS } from './adapters.ts';

describe('view adapters (kn-dev spec p3/12 C13)', () => {
  it('the flow adapter is registered', async () => {
    expect(Object.keys(VIEW_ADAPTERS)).toEqual(['flow']);
    const launch = VIEW_ADAPTERS.flow?.[FLOW_LAUNCH];
    expect(launch).toBeTypeOf('function');

    // It reads the flow, confirms with its display name, then launches one run on the record.
    const api = fakeApi({
      'GET /api/flows': () =>
        list([{ type: 'flows', id: 'f1', attributes: { displayName: 'Escalate' } }], '/api/flows'),
      'POST /api/flow-runs': () => jsonApi(201, { data: { type: 'flow-runs', id: 'run1', attributes: {} } }),
    });
    const confirm = vi.fn(async () => true);
    await launch?.({ flow: 'escalate', collection: 'events', id: 'e1' }, { client: api.client, confirm });
    expect(confirm).toHaveBeenCalledWith({ ...FLOW_LAUNCH_PROMPT, name: 'Escalate' });
    const run = api.requests.find((request) => request.method === 'POST');
    expect(run?.path).toBe('/api/flow-runs');
    expect(run?.body).toEqual({
      data: {
        type: 'flow-runs',
        attributes: { input: {} },
        relationships: {
          flow: { data: { type: 'flows', id: 'f1' } },
          record: { data: { type: 'events', id: 'e1' } },
        },
      },
    });
  });
});
