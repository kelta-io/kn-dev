/**
 * P9.14 — a module at the gate tree (spec: kn-dev/specs/p9/14-gate.md → R23–R27). Kelta Next
 * suite, black-box. One fixture module (support/module-node.ts) subscribed to `gateCol`, with a
 * `self` acting route, a route with no `tree`, and an event a flow starts on.
 *
 * Environment: support/org-tree.ts and support/sign-in.ts; the module fixture
 * (`MODULE_FIXTURE_ORIGIN`, default `https://module-fixture:8443`), which the stack must resolve
 * and trust (the p4 test overlay's `extra_hosts`, `KN_TLS_EXTRA_CA_FILE` and egress allow-list).
 */
import { test, expect } from '@playwright/test';

import { admin, call, checkHeadroom, expectError, isRecord, resourcesOf } from '../support/org-tree';
import { deleteFlow, poll } from '../support/async';
import { issuer, oidcClient, SIGN_IN_WAIT } from '../support/sign-in';
import { forSlice } from '../support/slices';
import {
  buildGateTree,
  expectedFor,
  gateIdsSeen,
  moveGateRecord,
  place,
  tearDownGate,
  VANTAGES,
  type GateTree,
} from '../support/gate-tree';
import {
  assertionClaims,
  bodyOf,
  callRoute,
  CLOSED_PATH,
  deliveries,
  installGateModule,
  principalOf,
  publishAt,
  removeGateModule,
  routeCalls,
  selfCall,
  type GateModule,
} from '../support/module-node';

function eventOf(body: Record<string, unknown>): Record<string, unknown> {
  return isRecord(body.event) ? body.event : {};
}

/** The record id a delivery names (`event.record.id`, else `event.recordId`). */
function recordOf(event: Record<string, unknown>): string | null {
  if (isRecord(event.record) && typeof event.record.id === 'string') return event.record.id;
  if (isRecord(event.payload) && typeof event.payload.recordId === 'string') return event.payload.recordId;
  return typeof event.recordId === 'string' ? event.recordId : null;
}

/**
 * The node a move left: `event-delivery.v1` carries the record's state before the write in
 * `previous`, its node at `previous.references.orgNode` (the RecordChanged payload's
 * `previousOrgNodeId`, 06 R36); a bare `previousOrgNodeId` is read too.
 */
function previousOf(event: Record<string, unknown>): unknown {
  const previous = isRecord(event.previous) ? event.previous : {};
  const references = isRecord(previous.references) ? previous.references : {};
  if (isRecord(references.orgNode) && typeof references.orgNode.id === 'string') return references.orgNode.id;
  if (isRecord(event.payload) && 'previousOrgNodeId' in event.payload) return event.payload.previousOrgNodeId;
  if (isRecord(event.record) && 'previousOrgNodeId' in event.record) return event.record.previousOrgNodeId;
  return event.previousOrgNodeId;
}

test.describe('P9.14 gate modules', forSlice('p9/14'), () => {
  test.describe.configure({ mode: 'serial', timeout: 600_000 });
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let tree: GateTree | undefined;
  let module: GateModule | undefined;
  const flows: string[] = [];
  const t = (): GateTree => tree as GateTree;
  const m = (): GateModule => module as GateModule;

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(600_000);
    await checkHeadroom(request);
    tree = await buildGateTree(playwright, request, 'mod', { nodeAdmin: true });
    module = await installGateModule(request, t().gateCol.name);
  });

  test.afterAll(async ({ request }) => {
    test.setTimeout(300_000);
    for (const id of flows) await deleteFlow(request, id);
    await removeGateModule(request, module);
    await tearDownGate(request, tree);
  });

  test("a delivery names the record's node, and a move the new and previous one", async ({ request }) => {
    // R23
    const created = await call(request, t().clients['A2-dept'], 'POST', `/api/${t().gateCol.name}`, {
      data: { type: t().gateCol.name, attributes: { name: `${t().word} by pDept` } },
    });
    expect(created.status, JSON.stringify(created.body)).toBe(201);
    const id = String((created.body.data as Record<string, unknown>).id);
    place(t(), 'gateCol', id, 'A2-dept');
    const forRecord = () => deliveries(m()).map((d) => eventOf(bodyOf(d))).filter((event) => recordOf(event) === id);
    const first = await poll(async () => forRecord(), (events) => events.length >= 1, 60_000);
    expect(first.length, 'the create is delivered').toBeGreaterThanOrEqual(1);
    expect(first[0].orgNodeId, 'the create names A2-dept').toBe(t().nodes['A2-dept']);
    await moveGateRecord(request, t(), id, 'B1');
    const both = await poll(async () => forRecord(), (events) => events.length >= 2, 60_000);
    expect(both.length, 'the move is delivered').toBeGreaterThanOrEqual(2);
    const moved = both[both.length - 1];
    expect(moved.orgNodeId, 'the move names B1').toBe(t().nodes.B1);
    expect(previousOf(moved), 'and the previous node').toBe(t().nodes['A2-dept']);
  });

  test('a self route call carries the binding and its delegated token reads only the subtree', async ({ request }) => {
    // R24
    for (const [v, key] of [['A1', 'pDual@A1'], ['B1', 'pDual@B1']] as const) {
      const { received, delegated } = await selfCall(request, m(), t().clients[v]);
      const caller = assertionClaims(received).caller;
      expect(isRecord(caller), 'the assertion names the caller').toBe(true);
      expect((caller as Record<string, unknown>).nid, `${v}'s nid`).toBe(t().nodes[v]);
      expect((caller as Record<string, unknown>).aid, `${v}'s aid`).toBe(t().assignments.get(key));
      expect(await gateIdsSeen(request, t(), delegated), `the delegated token at ${v} lists reach(${v})`).toEqual(expectedFor(t(), 'gateCol', v));
      const other = v === 'A1' ? 'B1' : 'A1';
      expectError(await call(request, delegated, 'GET', `/api/${t().gateCol.name}/${t().records[other]}`), 404, 'NOT_FOUND');
    }
  });

  test('a route with no tree is refused below the root and the module is not called', async ({ request }) => {
    // R25
    const before = routeCalls(m(), CLOSED_PATH).length;
    const refused = await request.fetch(`${t().clients.A1.base}/modules/${m().moduleId}${CLOSED_PATH}`, {
      method: 'GET',
      headers: { Accept: 'application/vnd.api+json', Authorization: `Bearer ${t().clients.A1.token}` },
      failOnStatusCode: false,
      maxRedirects: 0,
    });
    expect(refused.status()).toBe(403);
    const body: unknown = await refused.json().catch(() => ({}));
    const errors = isRecord(body) && Array.isArray(body.errors) ? body.errors : [];
    expect(errors.some((error) => isRecord(error) && error.code === 'ORG_NODE_NOT_ENFORCED'), JSON.stringify(body)).toBe(true);
    expect(routeCalls(m(), CLOSED_PATH).length, 'the module was not called').toBe(before);
    expect(await callRoute(request, m(), admin, CLOSED_PATH), 'from the root it reaches the module').toBe(200);
    expect(routeCalls(m(), CLOSED_PATH).length).toBe(before + 1);
  });

  test('a delegated token does not administer nodes', async ({ request }) => {
    // R26: any reason other than `delegated` fails the case
    const { delegated } = await selfCall(request, m(), t().nodeAdmin!.client);
    const listed = expectError(await call(request, delegated, 'GET', '/api/org-assignments'), 403, 'FORBIDDEN');
    expect(listed.meta?.reason).toBe('delegated');
    const created = expectError(
      await call(request, delegated, 'POST', '/api/org-nodes', {
        data: {
          type: 'org-nodes',
          attributes: { name: `${t().word} delegated`, nodeType: t().types.customer },
          relationships: { parent: { data: { type: 'org-nodes', id: t().nodes.A } } },
        },
      }),
      403,
      'FORBIDDEN',
    );
    expect(created.meta?.reason).toBe('delegated');
  });

  test('a module event at A2 runs its flow at A2', async ({ request }) => {
    // R27
    const me = await call(request, admin, 'GET', '/api/me');
    const flow = await call(request, admin, 'POST', '/api/flows', {
      data: {
        type: 'flows',
        attributes: {
          name: `acc-g14-flow-${t().word}`.slice(0, 60),
          displayName: 'P9.14 gate event flow',
          active: true,
          trigger: { type: 'event', config: { event: m().event } },
          runAs: String((me.body.data as Record<string, unknown> & { attributes: Record<string, unknown> }).attributes.email),
          definition: { startAt: 'Done', states: { Done: { type: 'succeed' } } },
        },
      },
    });
    expect(flow.status, JSON.stringify(flow.body)).toBe(201);
    const flowId = String((flow.body.data as Record<string, unknown>).id);
    flows.push(flowId);
    const principal = await principalOf(m());
    await publishAt(request, m(), principal, t().nodes.A2);
    const runs = await poll(
      async () => resourcesOf(await call(request, admin, 'GET', `/api/flow-runs?filter[flow]=${flowId}&page[size]=50`)),
      (rows) => rows.length >= 1,
      60_000,
    );
    expect(runs.length, 'the event started one run').toBe(1);
    const run = runs[0].id;
    place(t(), 'eventRun', run, 'A2');
    for (const v of VANTAGES) {
      const read = await call(request, t().clients[v], 'GET', `/api/flow-runs/${run}`);
      if (expectedFor(t(), 'eventRun', v).includes(run)) expect(read.status, `${v} reads the run`).toBe(200);
      else expectError(read, 404, 'NOT_FOUND');
      const listed = resourcesOf(await call(request, t().clients[v], 'GET', `/api/flow-runs?filter[flow]=${flowId}&page[size]=50`)).map((row) => row.id);
      expect(listed, `${v} lists the run`).toEqual(expectedFor(t(), 'eventRun', v));
    }
  });
});

