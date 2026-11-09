/**
 * P3.02 — flow definitions and the automation catalogs: `flows`, `flow-tools`, `trigger-types`
 * (spec: kn-dev/specs/p3/02-flow-definitions.md, §6).
 *
 * Kelta Next only. Black-box through the generic config routes. Status (2026-11-08): written
 * with the spec, not yet run; every case skips until slice p3/02 is built. Environment:
 * support/api.ts.
 *
 * Slice p3/02 ships no tool and only the `manual` trigger type, so every flow here uses pass,
 * choice, succeed and fail states. Each case deletes the flows it created.
 */
import { expect, test } from '@playwright/test';

import {
  admin,
  call,
  create,
  errorsOf,
  expectError,
  member,
  need,
  resourceOf,
  resourcesOf,
  show,
  tenantB,
  uniqueName,
  update,
} from '../support/api';
import { createFlow, deleteFlow, passThrough, postFlow } from '../support/flows';
import { forSlice, sliceBuilt } from '../support/slices';

const POINTER = '/data/attributes/definition';

test.describe('P3.02 flow definitions', forSlice('p3/02'), () => {
  const created: string[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of created.splice(0)) await deleteFlow(request, admin, id);
  });

  test('a manual flow with pass and succeed states saves', async ({ request }) => {
    const flow = await createFlow(request, admin, {
      definition: {
        startAt: 'Shape',
        states: {
          Shape: { type: 'pass', parameters: { 'amount.$': '$.input.amount', fixed: 'x' }, resultPath: '$.shaped', next: 'Done' },
          Done: { type: 'succeed' },
        },
      },
    });
    created.push(flow.id);
    expect(flow.attributes).toMatchObject({ active: true, trigger: { type: 'manual' }, stepLogging: 'full' });
  });

  test('every graph problem is reported at once at its pointer', async ({ request }) => {
    const result = await postFlow(request, admin, {
      definition: {
        startAt: 'Missing',
        states: {
          A: { type: 'pass', next: 'Nowhere' },
          B: { type: 'pass', next: 'A', end: true },
          C: { type: 'pass' },
        },
      },
    });
    expect(result.status, show(result)).toBe(422);
    const found = errorsOf(result).map((error) => `${error.code} ${error.source?.pointer}`);
    expect(found).toEqual(
      expect.arrayContaining([
        `FLOW_START_UNKNOWN ${POINTER}/startAt`,
        `FLOW_TARGET_UNKNOWN ${POINTER}/states/A/next`,
        `FLOW_STATE_EXIT ${POINTER}/states/B`,
        `FLOW_STATE_EXIT ${POINTER}/states/C`,
      ]),
    );
  });

  test('an unreachable state is refused', async ({ request }) => {
    const result = await postFlow(request, admin, {
      definition: {
        startAt: 'A',
        states: { A: { type: 'succeed' }, Orphan: { type: 'succeed' } },
      },
    });
    expectError(result, 422, 'FLOW_STATE_UNREACHABLE', `${POINTER}/states/Orphan`);
  });

  test('a task naming an unknown tool is refused', async ({ request }) => {
    const result = await postFlow(request, admin, {
      definition: {
        startAt: 'Do',
        states: { Do: { type: 'task', tool: 'core.not-a-tool', parameters: {}, end: true } },
      },
    });
    expectError(result, 422, 'FLOW_TOOL_UNKNOWN', `${POINTER}/states/Do/tool`);
  });

  test('a malformed dynamic value is refused', async ({ request }) => {
    const result = await postFlow(request, admin, {
      definition: {
        startAt: 'Shape',
        states: { Shape: { type: 'pass', parameters: { 'amount.$': 'input.amount[' }, end: true } },
      },
    });
    expectError(result, 422, 'FLOW_PATH_INVALID', `${POINTER}/states/Shape/parameters/amount.$`);
  });

  test('an unknown trigger type is refused', async ({ request }) => {
    const result = await postFlow(request, admin, { trigger: { type: 'carrier-pigeon', config: {} } });
    expectError(result, 400, 'reference', '/data/attributes/trigger/type');
  });

  test('choice rules use the structured operators', async ({ request }) => {
    const ok = await postFlow(request, admin, {
      definition: {
        startAt: 'Size',
        states: {
          Size: {
            type: 'choice',
            choices: [
              { and: [{ variable: '$.input.amount', operator: 'gt', value: 100 }, { variable: '$.input.kind', operator: 'in', value: ['a', 'b'] }], next: 'Big' },
              { not: { variable: '$.input.note', operator: 'isPresent', value: true }, next: 'Small' },
            ],
            default: 'Small',
          },
          Big: { type: 'succeed' },
          Small: { type: 'succeed' },
        },
      },
    });
    expect(ok.status, show(ok)).toBe(201);
    created.push(resourceOf(ok).id);
    const bad = await postFlow(request, admin, {
      definition: {
        startAt: 'Size',
        states: {
          Size: { type: 'choice', choices: [{ variable: '$.input.amount', operator: 'NumericGreaterThan', value: 1, next: 'Done' }], default: 'Done' },
          Done: { type: 'succeed' },
        },
      },
    });
    expect(bad.status, show(bad)).toBe(422);
  });

  test('retired and unknown state types are refused', async ({ request }) => {
    for (const type of ['DELAY', 'CREATE_TASK', 'Task', 'invokeFlow']) {
      const result = await postFlow(request, admin, {
        definition: { startAt: 'X', states: { X: { type, end: true } } },
      });
      expectError(result, 422, 'FLOW_STATE_TYPE_UNKNOWN', `${POINTER}/states/X/type`);
    }
  });

  test('a definition over max-states is refused', async ({ request }) => {
    const states: Record<string, unknown> = {};
    for (let i = 0; i < 201; i += 1) states[`S${i}`] = i === 200 ? { type: 'succeed' } : { type: 'pass', next: `S${i + 1}` };
    const result = await postFlow(request, admin, { definition: { startAt: 'S0', states } });
    const error = expectError(result, 422, 'FLOW_LIMIT_EXCEEDED');
    expect(JSON.stringify(error)).toContain('flows.definition.max-states');
  });

  test('maxRetries above the limit is refused', async ({ request }) => {
    const result = await postFlow(request, admin, {
      definition: {
        startAt: 'P',
        states: {
          P: { type: 'parallel', branches: [passThrough()], retry: [{ errorEquals: ['States.ALL'], maxRetries: 11 }], end: true },
        },
      },
    });
    expect(result.status, show(result)).toBe(422);
  });

  test('a wait state saves once wait lands', async ({ request }) => {
    const result = await postFlow(request, admin, {
      definition: { startAt: 'W', states: { W: { type: 'wait', seconds: 5, next: 'D' }, D: { type: 'succeed' } } },
    });
    if (!sliceBuilt('p3/08')) {
      expectError(result, 422, 'FLOW_STATE_TYPE_UNAVAILABLE', `${POINTER}/states/W/type`);
      return;
    }
    // Spec p3/08 C1: the wait state lands, so no state type is unavailable.
    expect(result.status, show(result)).toBe(201);
    created.push(resourceOf(result).id);
  });

  test('each save is a version with a diff', async ({ request }) => {
    const flow = await createFlow(request, admin, { definition: passThrough({ v: 1 }) });
    created.push(flow.id);
    const saved = await update(request, admin, `/api/flows/${flow.id}`, 'flows', flow.id, { definition: passThrough({ v: 2 }) });
    expect(saved.status, show(saved)).toBe(200);
    const history = await call(request, admin, 'GET', `/api/flows/${flow.id}/_history`);
    expect(history.status, show(history)).toBe(200);
    expect(resourcesOf(history).length).toBeGreaterThanOrEqual(2);
    const publish = await call(request, admin, 'POST', `/api/flows/${flow.id}/publish`, {});
    expect([404, 405], 'no separate publish').toContain(publish.status);
  });

  test('the catalogs are readable and refuse tenant writes', async ({ request }) => {
    const triggers = await call(request, admin, 'GET', '/api/trigger-types?filter[key]=manual');
    expect(triggers.status, show(triggers)).toBe(200);
    expect(resourcesOf(triggers)[0]?.attributes).toMatchObject({ key: 'manual', requiresRunAs: false });
    const tools = await call(request, admin, 'GET', '/api/flow-tools');
    expect(tools.status, show(tools)).toBe(200);
    const trigger = await create(request, admin, '/api/trigger-types', 'trigger-types', { key: 'tenant-made', displayName: 'x' });
    expect([403, 405], show(trigger)).toContain(trigger.status);
    const core = await create(request, admin, '/api/flow-tools', 'flow-tools', { key: 'core.tenant-made', kind: 'core', displayName: 'x' });
    expect([403, 422], show(core)).toContain(core.status);
  });

  test('a member can neither read nor write flows', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const flow = await createFlow(request, admin, {});
    created.push(flow.id);
    expect([403, 404]).toContain((await call(request, asMember, 'GET', `/api/flows/${flow.id}`)).status);
    expect((await postFlow(request, asMember, {})).status).toBe(403);
  });

  test('flow names are unique per tenant', async ({ request }) => {
    const name = uniqueName('acc-flow').replace(/_/g, '-');
    const first = await createFlow(request, admin, { name });
    created.push(first.id);
    const second = await postFlow(request, admin, { name });
    expectError(second, 400, 'unique', '/data/attributes/name');
  });

  test("another tenant's flows are invisible", async ({ request }) => {
    const other = need(tenantB, 'TENANT_B_BASE_URL and TENANT_B_TOKEN are not set');
    const flow = await createFlow(request, admin, {});
    created.push(flow.id);
    expect((await call(request, other, 'GET', `/api/flows/${flow.id}`)).status).toBe(404);
  });
});
