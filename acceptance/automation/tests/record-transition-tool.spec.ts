/**
 * P10.01 record.transition: a flow fires a lifecycle transition as its actor
 * (spec: kn-dev/specs/p10/01-lifecycles.md R21, §6).
 *
 * Kelta Next only. Black-box through `/api/flows`, `/api/flow-runs`, `/api/lifecycles` and the
 * record routes of a scratch collection.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import {
  admin,
  call,
  create,
  dropScratch,
  resourceOf,
  scratchCollection,
  show,
  uniqueName,
  type Resource,
  type Scratch,
} from '../support/api';
import { createFlow, deleteFlow, errorNameOf, finishedRun, launched, outputOf } from '../support/flows';
import { forSlice } from '../support/slices';

const STATES = ['draft', 'sent', 'void'];

test.describe('P10.01 record.transition', forSlice('p10/01'), () => {
  const flows: string[] = [];
  const lifecycles: string[] = [];
  const scratches: Scratch[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of flows.splice(0).reverse()) await deleteFlow(request, admin, id);
    for (const id of lifecycles.splice(0)) await call(request, admin, 'DELETE', `/api/lifecycles/${id}`);
    for (const scratch of scratches.splice(0)) await dropScratch(request, admin, scratch);
  });

  async function setup(request: APIRequestContext): Promise<{ target: Scratch; record: Resource }> {
    const target = await scratchCollection(request, admin, [
      { name: 'title', type: 'STRING' },
      { name: 'stage', type: 'PICKLIST', picklist: { values: STATES.map((value) => ({ value })), restricted: true } },
    ]);
    scratches.push(target);
    const made = await call(request, admin, 'POST', '/api/lifecycles', {
      data: {
        type: 'lifecycles',
        attributes: {
          name: uniqueName('lc'), collection: target.name, field: 'stage', initialState: 'draft',
          states: [{ name: 'draft' }, { name: 'sent' }, { name: 'void', final: true }],
          transitions: [
            { name: 'send', from: ['draft'], to: 'sent' },
            { name: 'withdraw', from: ['draft', 'sent'], to: 'void' },
          ],
        },
      },
    });
    expect(made.status, show(made)).toBe(201);
    lifecycles.push(resourceOf(made).id);
    const record = await create(request, admin, `/api/${target.name}`, target.name, { title: 'q' });
    expect(record.status, show(record)).toBe(201);
    return { target, record: resourceOf(record) };
  }

  async function run(request: APIRequestContext, parameters: Record<string, unknown>): Promise<Resource> {
    const flow = await createFlow(request, admin, {
      definition: {
        startAt: 'Do',
        states: { Do: { type: 'task', tool: 'record.transition', parameters, resultPath: '$.result', end: true } },
      },
    });
    flows.push(flow.id);
    return finishedRun(request, admin, await launched(request, admin, flow.id, {}));
  }

  test('a flow fires a transition as its actor; its errors are the route\'s', async ({ request }) => {
    const { target, record } = await setup(request);
    const sent = await run(request, { collection: target.name, id: record.id, transition: 'send' });
    expect(sent.attributes.status, JSON.stringify(sent.attributes)).toBe('SUCCEEDED');
    expect(outputOf(sent).result).toMatchObject({ type: 'record-transitions', attributes: { fromState: 'draft', toState: 'sent' } });
    const again = await run(request, { collection: target.name, id: record.id, transition: 'send' });
    expect(again.attributes.status).toBe('FAILED');
    expect(errorNameOf(again)).toBe('Record.Conflict');
  });

  test('a record.update that changes the bound field is Record.Invalid', async ({ request }) => {
    const { target, record } = await setup(request);
    const flow = await createFlow(request, admin, {
      definition: {
        startAt: 'Do',
        states: { Do: { type: 'task', tool: 'record.update', parameters: { collection: target.name, id: record.id, attributes: { stage: 'void' } }, resultPath: '$.result', end: true } },
      },
    });
    flows.push(flow.id);
    const failed = await finishedRun(request, admin, await launched(request, admin, flow.id, {}));
    expect(failed.attributes.status).toBe('FAILED');
    expect(errorNameOf(failed)).toBe('Record.Invalid');
  });
});
