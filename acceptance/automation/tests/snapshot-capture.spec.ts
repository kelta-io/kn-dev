/**
 * P10.07 R22, R23: the flow tools `snapshot.capture` and `snapshot.read` (spec:
 * kn-dev/specs/p10/07-data-snapshots.md, §6).
 *
 * Kelta Next only. Status: written with the slice, not run on a stack yet; every case skips until
 * slice p10/07 is built. The in-process proof is kn-core's `snapshot_tools` (the tools over
 * `data_snapshots::capture::{prepare, write}`) and `authz_it::data_snapshots`.
 */
import { expect, test } from '@playwright/test';

import { admin, call, create, resourceOf, show, uniqueName } from '../support/api';
import { createFlow, deleteFlow, finishedRun, launched, outputOf } from '../support/flows';
import { forSlice } from '../support/slices';

test.describe('P10.07 snapshot flow tools', forSlice('p10/07'), () => {
  test('a flow pins settings as its actor and reads the pinned values back', async ({ request }) => {
    const name = uniqueName('acc-spec').replace(/_/g, '-');
    const made = await create(request, admin, '/api/snapshot-specs', 'snapshot-specs', {
      name,
      settings: [{ key: 'snapshots.max-items' }],
    });
    expect(made.status, show(made)).toBe(201);
    const flow = await createFlow(request, admin, {
      name: uniqueName('acc-snap').replace(/_/g, '-'),
      definition: {
        startAt: 'Pin',
        states: {
          Pin: { type: 'task', tool: 'snapshot.capture', parameters: { spec: name }, resultPath: '$.pin', next: 'Read' },
          Read: {
            type: 'task',
            tool: 'snapshot.read',
            parameters: { 'id.$': '$.pin.id', kind: 'setting' },
            resultPath: '$.pinned',
            end: true,
          },
        },
      },
    });
    try {
      const run = await finishedRun(request, admin, await launched(request, admin, flow.id, {}));
      expect(run.attributes.status, JSON.stringify(run)).toBe('SUCCEEDED');
      const output = outputOf(run) as { pin?: { id?: string; digest?: string }; pinned?: { items?: unknown[] } };
      expect(output.pin?.digest).toBeTruthy();
      expect(output.pinned?.items?.length).toBe(1);
      await call(request, admin, 'DELETE', `/api/data-snapshots/${output.pin?.id ?? ''}`);
    } finally {
      await deleteFlow(request, admin, flow.id);
      await call(request, admin, 'DELETE', `/api/snapshot-specs/${resourceOf(made).id}`);
    }
  });
});
