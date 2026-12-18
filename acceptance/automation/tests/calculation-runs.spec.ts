/**
 * P10.06 calculation runs (spec: kn-dev/specs/p10/06-calculation-runs.md, §6).
 *
 * Kelta Next only. Black-box through `/api/calculation-kinds` and `/api/calculation-runs`.
 * Set CALC_ACCEPTANCE_KIND to a fixture kind with an installed deterministic calculator and a
 * snapshot spec, and CALC_ACCEPTANCE_SUBJECT to one readable subject's prefixed ID. The calculator
 * must produce one result for the subject and the kind must allow an omitted as-of date.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import { createConnection } from 'node:net';
import { createInterface } from 'node:readline';

import { admin, call, expectError, member, need, resourceOf, resourcesOf, RUN_WAIT_MS, show, tenantB, uniqueName, until } from '../support/api';
import { createFlow, deleteFlow, finishedRun, launched, outputOf } from '../support/flows';
import { forSlice } from '../support/slices';
import { assignments, decide, emailOf, postProcess, recall, step, submit } from '../support/approvals';

const RUNS = '/api/calculation-runs';
const TERMINAL = ['CALCULATED', 'FAILED', 'CANCELLED', 'CLOSED'];

function run(request: APIRequestContext, attributes: Record<string, unknown>, verifies?: string) {
  return call(request, admin, 'POST', RUNS, {
    data: {
      type: 'calculation-runs',
      attributes,
      ...(verifies && { relationships: { verifies: { data: { type: 'calculation-runs', id: verifies } } } }),
    },
  });
}

async function calculated(request: APIRequestContext, id: string) {
  const response = await until(
    () => call(request, admin, 'GET', `${RUNS}/${id}`),
    (result) => result.status === 200 && TERMINAL.includes(String(resourceOf(result).attributes.status)),
    RUN_WAIT_MS,
  );
  expect(response.status, show(response)).toBe(200);
  const row = resourceOf(response);
  expect(row.attributes.status, show(response)).toBe('CALCULATED');
  return row;
}

function fixture() {
  const kind = process.env.CALC_ACCEPTANCE_KIND;
  const subject = process.env.CALC_ACCEPTANCE_SUBJECT;
  test.skip(!kind || !subject, 'needs CALC_ACCEPTANCE_KIND and CALC_ACCEPTANCE_SUBJECT');
  return { kind, key: uniqueName('acc-calc'), subjects: { ids: [subject] } };
}

test.describe('P10.06 calculation runs', forSlice('p10/06'), () => {
  test('the catalog of kinds is readable and read-only', async ({ request }) => {
    const kinds = await call(request, admin, 'GET', '/api/calculation-kinds');
    expect(kinds.status, show(kinds)).toBe(200);
    const row = resourcesOf(kinds)[0];
    if (row !== undefined) {
      const write = await call(request, admin, 'DELETE', `/api/calculation-kinds/${row.id}`);
      expect([403, 405], show(write)).toContain(write.status);
    }
  });

  test('a run of an unknown kind is refused', async ({ request }) => {
    const result = await call(request, admin, 'POST', '/api/calculation-runs', {
      data: {
        type: 'calculation-runs',
        attributes: { kind: 'no-such-kind', key: 'k', subjects: { ids: [] } },
      },
    });
    expect(result.status, show(result)).toBeGreaterThanOrEqual(400);
    expect(result.status, show(result)).toBeLessThan(500);
  });

  test('a run needs exactly one of filter and ids', async ({ request }) => {
    const kinds = resourcesOf(await call(request, admin, 'GET', '/api/calculation-kinds'));
    test.skip(kinds.length === 0, 'no kind on this stack');
    const key = String(kinds[0]?.attributes?.key ?? '');
    const result = await call(request, admin, 'POST', '/api/calculation-runs', {
      data: { type: 'calculation-runs', attributes: { kind: key, key: `k-${Date.now()}`, subjects: {} } },
    });
    expectError(result, 400, 'required', '/data/attributes/subjects');
  });

  test('a wire subject ID produces one result and a later version can reuse its original snapshot', async ({ request }) => {
    const input = fixture();
    const created = await run(request, input);
    expect(created.status, show(created)).toBe(201);
    const first = await calculated(request, resourceOf(created).id);
    expect(first.attributes).toMatchObject({ version: 1, subjectsSucceeded: 1, resultRecords: 1 });
    const snapshot = first.relationships?.snapshot?.data;
    expect(snapshot).toMatchObject({ type: 'data-snapshots', id: expect.any(String) });

    const missingReason = await run(request, input);
    expectError(missingReason, 400, 'required', '/data/attributes/reason');

    const wrongKey = await run(request, { ...input, key: uniqueName('other'), snapshotFrom: first.id });
    expectError(wrongKey, 400, 'reference', '/data/attributes/snapshotFrom');

    const createdAgain = await run(request, { ...input, reason: 'Same configuration', snapshotFrom: first.id });
    expect(createdAgain.status, show(createdAgain)).toBe(201);
    const second = await calculated(request, resourceOf(createdAgain).id);
    expect(second.attributes).toMatchObject({ version: 2, subjectsSucceeded: 1, resultRecords: 1 });
    expect(second.relationships?.snapshot?.data).toEqual(snapshot);
  });

  test('VERIFY replays stored inputs with the recorded engine and writes no result records', async ({ request }) => {
    const input = fixture();
    const created = await run(request, input);
    expect(created.status, show(created)).toBe(201);
    const original = await calculated(request, resourceOf(created).id);
    const close = await call(request, admin, 'PATCH', `${RUNS}/${original.id}`, {
      data: { type: 'calculation-runs', attributes: { status: 'CLOSED' } },
    });
    expect(close.status, show(close)).toBe(200);
    expect(resourceOf(close).attributes.status).toBe('CLOSED');

    const snapshot = original.relationships?.snapshot?.data as { id: string };
    const pin = await call(request, admin, 'GET', `/api/data-snapshots/${snapshot.id}`);
    expect(pin.status, show(pin)).toBe(200);
    if (process.env.CALC_ACCEPTANCE_DELETE_PIN === '1') {
      const dropPin = await call(request, admin, 'DELETE', `/api/data-snapshots/${snapshot.id}`);
      expectError(dropPin, 409, 'IN_USE');
    }
    const cancel = await call(request, admin, 'PATCH', `${RUNS}/${original.id}`, {
      data: { type: 'calculation-runs', attributes: { status: 'CANCELLED', reason: 'Acceptance' } },
    });
    expect(cancel.status, show(cancel)).toBe(409);

    const replay = await run(request, { kind: input.kind, key: input.key, mode: 'VERIFY', snapshotFrom: original.id }, original.id);
    expect(replay.status, show(replay)).toBe(201);
    const verified = await calculated(request, resourceOf(replay).id);
    expect(verified.attributes).toMatchObject({ subjectsMatched: 1, subjectsDiffer: 0, resultRecords: 0 });
    expect(verified.attributes.engine).toEqual(original.attributes.engine);
    expect(verified.relationships?.snapshot?.data).toEqual(original.relationships?.snapshot?.data);
  });

  test('the engine sets result relationships and the output collection refuses direct writes', async ({ request }) => {
    const collection = process.env.CALC_ACCEPTANCE_RESULT_COLLECTION;
    test.skip(!collection, 'needs CALC_ACCEPTANCE_RESULT_COLLECTION with run and person lookup fields');
    const input = fixture();
    const created = await run(request, input);
    expect(created.status, show(created)).toBe(201);
    const original = await calculated(request, resourceOf(created).id);
    const outputs = await call(request, admin, 'GET', `/api/${collection}?filter[run][eq]=${original.id}`);
    expect(outputs.status, show(outputs)).toBe(200);
    const [output] = resourcesOf(outputs);
    expect(resourcesOf(outputs)).toHaveLength(1);
    expect(output?.relationships?.run?.data).toEqual({ type: 'calculation-runs', id: original.id });
    expect(output?.relationships?.person?.data).toMatchObject({ id: input.subjects.ids[0] });

    const edit = await call(request, admin, 'PATCH', `/api/${collection}/${output?.id}`, {
      data: { type: collection, id: output?.id, attributes: { total: '1.00' } },
    });
    expectError(edit, 403, 'derivedRow');
  });

  test('another tenant cannot read a run or its subjects', async ({ request }) => {
    const outsider = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const created = await run(request, fixture());
    expect(created.status, show(created)).toBe(201);
    const id = resourceOf(created).id;
    for (const path of [`${RUNS}/${id}`, `${RUNS}/${id}/subjects`]) {
      const response = await call(request, outsider, 'GET', path);
      expect(response.status, show(response)).toBe(404);
    }
  });

  test('a configured review stage holds close until an approval fires it', async ({ request }) => {
    const input = fixture();
    const states = ['QUEUED', 'PLANNING', 'CALCULATING', 'CALCULATED', 'REVIEW', 'CLOSED', 'FAILED', 'CANCELLED']
      .map((name) => ({ name, final: ['CLOSED', 'FAILED', 'CANCELLED'].includes(name) }));
    const transitions = [
      ['plan', 'QUEUED', 'PLANNING'], ['compute', 'PLANNING', 'CALCULATING'],
      ['calculated', 'CALCULATING', 'CALCULATED'], ['review', 'CALCULATED', 'REVIEW'],
      ['close', 'REVIEW', 'CLOSED'], ['fail-queued', 'QUEUED', 'FAILED'],
      ['fail-planning', 'PLANNING', 'FAILED'], ['fail-calculating', 'CALCULATING', 'FAILED'],
      ['cancel-queued', 'QUEUED', 'CANCELLED'], ['cancel-calculating', 'CALCULATING', 'CANCELLED'],
    ].map(([name, source, to]) => ({
      name, from: [source], to,
      ...(name === 'review' ? { reason: 'required', guard: 'subjectsSucceeded > 0', guardMessage: 'A result is required' } : {}),
      ...(name === 'close' ? { approvalOnly: true, reason: 'required' } : {}),
    }));
    const listed = await call(request, admin, 'GET', '/api/lifecycles?filter[name][eq]=calculation-stages');
    expect(listed.status, show(listed)).toBe(200);
    const [definition] = resourcesOf(listed);
    expect(definition).toBeDefined();
    const definitionId = definition.id;
    const baseline = { states: definition.attributes.states, transitions: definition.attributes.transitions };
    const configure = (attributes: Record<string, unknown>) => call(request, admin, 'PATCH', `/api/lifecycles/${definitionId}`, {
      data: { type: 'lifecycles', id: definitionId, attributes },
    });
    expectError(await configure({ states: states.filter(({ name }) => name !== 'PLANNING') }), 400, 'lifecycleEngineStage');
    const configured = await configure({ states, transitions });
    expect(configured.status, show(configured)).toBe(200);
    let processId: string | undefined;
    let requestId: string | undefined;
    let runId: string | undefined;
    let closedRun = false;
    try {
      const created = await run(request, input);
      expect(created.status, show(created)).toBe(201);
      runId = resourceOf(created).id;
      const row = await calculated(request, runId);
      const move = (status: string, reason?: string) => call(request, admin, 'PATCH', `${RUNS}/${row.id}`, {
        data: { type: 'calculation-runs', id: row.id, attributes: { status, reason } },
      });
      expectError(await move('CLOSED'), 409, 'TRANSITION_NOT_ALLOWED');
      expectError(await move('REVIEW'), 400, 'required', '/data/attributes/reason');
      const review = await move('REVIEW', 'Review the calculated result');
      expect(review.status, show(review)).toBe(200);
      expect(resourceOf(review).attributes.status).toBe('REVIEW');
      expectError(await configure({ active: false }), 409, 'IN_USE');
      expectError(await move('CLOSED'), 403, 'FORBIDDEN');
      const target = { name: 'calculation-runs', id: '' };
      const process = await postProcess(request, target, {
        fieldUpdates: {},
        allowSelfApproval: true,
        steps: [step('Review calculated output', [{ user: await emailOf(request, admin) }])],
        outcomeTransitions: { approve: { lifecycle: 'calculation-stages', transition: 'close' } },
      });
      expect(process.status, show(process)).toBe(201);
      processId = resourceOf(process).id;
      const submitted = await submit(request, admin, target, row.id, { process: processId });
      expect(submitted.status, show(submitted)).toBe(201);
      requestId = resourceOf(submitted).id;
      const [assignment] = await assignments(request, admin, requestId);
      expect(assignment?.attributes.status).toBe('PENDING');
      expect((await decide(request, admin, assignment.id, 'APPROVED')).status).toBeGreaterThanOrEqual(400);
      const approval = await decide(request, admin, assignment.id, 'APPROVED', 'Reviewed the calculated output');
      expect(approval.status, show(approval)).toBe(200);
      const closed = await call(request, admin, 'GET', `${RUNS}/${row.id}`);
      expect(closed.status, show(closed)).toBe(200);
      expect(resourceOf(closed).attributes.status).toBe('CLOSED');
      closedRun = true;
    } finally {
      if (requestId !== undefined) await recall(request, admin, requestId);
      if (processId !== undefined) await call(request, admin, 'DELETE', `/api/approval-processes/${processId}`);
      if (runId !== undefined && !closedRun) {
        await call(request, admin, 'PATCH', `${RUNS}/${runId}`, {
          data: { type: 'calculation-runs', id: runId, attributes: { status: 'CANCELLED', reason: 'Acceptance fixture cleanup' } },
        });
      }
      const restored = await configure(baseline);
      expect(restored.status, show(restored)).toBe(200);
    }
  });

  test('the run stages publish one record event each and create and close are audited', async ({ request }) => {
    const url = process.env.CALC_ACCEPTANCE_NATS_URL;
    test.skip(!url, 'needs the isolated stack NATS endpoint');
    const input = fixture();
    const endpoint = new URL(url!);
    const socket = createConnection({ host: endpoint.hostname, port: Number(endpoint.port || 4222) });
    const lines = createInterface({ input: socket, crlfDelay: Infinity });
    const stages: { stage: string; previous: string | null; type: string; record: string }[] = [];
    try {
      await new Promise<void>((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error('NATS subscription did not become ready')), 5_000);
        socket.on('error', (error) => { clearTimeout(timer); reject(error); });
        socket.once('connect', () => socket.write('CONNECT {"verbose":false}\r\nSUB kelta.record.changed.*.calculation-runs 1\r\nPING\r\n'));
        lines.on('line', (line) => {
          if (line === 'PING') socket.write('PONG\r\n');
          if (line === 'PONG') { clearTimeout(timer); resolve(); }
          if (!line.startsWith('{')) return;
          const event = JSON.parse(line);
          if (event.payload?.data?.key !== input.key) return;
          stages.push({
            stage: event.payload.data.status, previous: event.payload.previousData?.status ?? null,
            type: event.eventType, record: event.payload.recordId,
          });
        });
      });
      const created = await run(request, input);
      expect(created.status, show(created)).toBe(201);
      const row = await calculated(request, resourceOf(created).id);
      const closed = await call(request, admin, 'PATCH', `${RUNS}/${row.id}`, {
        data: { type: 'calculation-runs', id: row.id, attributes: { status: 'CLOSED' } },
      });
      expect(closed.status, show(closed)).toBe(200);
      await expect.poll(() => stages.map(({ stage }) => stage), { timeout: 15_000 })
        .toEqual(['QUEUED', 'PLANNING', 'CALCULATING', 'CALCULATED', 'CLOSED']);
      expect(stages.map(({ previous }) => previous)).toEqual([null, 'QUEUED', 'PLANNING', 'CALCULATING', 'CALCULATED']);
      expect(stages.map(({ type }) => type)).toEqual(['record.created', ...Array(4).fill('record.updated')]);
      expect(new Set(stages.map(({ record }) => record)).size).toBe(1);
      for (const eventType of ['created', 'closed']) {
        await expect.poll(async () => {
          const audit = await call(request, admin, 'GET', `/api/audit-events?filter[eventType][eq]=calculation-run.${eventType}&sort=-occurredAt&page[size]=20`);
          return audit.status === 200 && resourcesOf(audit).some((event) => JSON.stringify(event).includes(input.key));
        }, { timeout: 15_000 }).toBe(true);
      }
    } finally {
      lines.close();
      socket.destroy();
    }
  });

  test('calculation.run returns the completed calculation from one durable flow step', async ({ request }) => {
    const input = fixture();
    const flow = await createFlow(request, admin, {
      definition: {
        startAt: 'Calculate',
        states: { Calculate: { type: 'task', tool: 'calculation.run', parameters: input, resultPath: '$.result', end: true } },
      },
    });
    try {
      const finished = await finishedRun(request, admin, await launched(request, admin, flow.id, {}));
      expect(finished.attributes.status, JSON.stringify(finished.attributes)).toBe('SUCCEEDED');
      const result = outputOf(finished).result;
      expect(result).toMatchObject({ run: expect.stringMatching(/^cru_/), status: 'CALCULATED', subjectsSucceeded: 1 });
      const found = await call(request, admin, 'GET', `${RUNS}?filter[kind]=${input.kind}&filter[key]=${input.key}`);
      expect(found.status, show(found)).toBe(200);
      expect(resourcesOf(found)).toHaveLength(1);
    } finally {
      await deleteFlow(request, admin, flow.id);
    }
  });

  test('a refused calculation raises Calculation.Failed and can be caught by the flow', async ({ request }) => {
    const subject = process.env.CALC_ACCEPTANCE_REFUSED_SUBJECT;
    test.skip(!subject, 'needs a fixture subject for which the calculator refuses');
    const input = { ...fixture(), subjects: { ids: [subject] } };
    const flow = await createFlow(request, admin, {
      definition: {
        startAt: 'Calculate',
        states: {
          Calculate: {
            type: 'task', tool: 'calculation.run', parameters: input,
            catch: [{ errorEquals: ['Calculation.Failed'], resultPath: '$.failure', next: 'Caught' }],
            end: true,
          },
          Caught: { type: 'succeed' },
        },
      },
    });
    try {
      const finished = await finishedRun(request, admin, await launched(request, admin, flow.id, {}));
      expect(finished.attributes.status, JSON.stringify(finished.attributes)).toBe('SUCCEEDED');
      expect(outputOf(finished).failure).toMatchObject({ name: 'Calculation.Failed', cause: 'SUBJECT_FAILED' });
    } finally {
      await deleteFlow(request, admin, flow.id);
    }
  });

  test('a member without RUN_CALCULATIONS cannot start a run', async ({ request }) => {
    const client = need(member, 'needs MEMBER_TOKEN');
    const input = fixture();
    const result = await call(request, client, 'POST', RUNS, {
      data: { type: 'calculation-runs', attributes: input },
    });
    expect(result.status, show(result)).toBe(403);
  });
});
