/**
 * P10.02 `record.transaction` (spec: kn-dev/specs/p10/02-atomic-writes.md R25, R26).
 *
 * Kelta Next only. Black-box through `/api/flows`, `/api/flow-runs` and the record routes of a
 * scratch collection. Status: written with the slice, not run here; every case skips until slice
 * p10/02 is built. Environment: support/api.ts. The in-process proof with the real run engine is
 * kn-core `authz_it::record_tools::a_transaction_step_is_all_or_nothing`.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import {
  admin,
  call,
  dropScratch,
  isRecord,
  resourceOf,
  resourcesOf,
  scratchCollection,
  show,
  type Resource,
  type Scratch,
  type ScratchField,
} from '../support/api';
import { createFlow, deleteFlow, finishedRun, launched, outputOf } from '../support/flows';
import { forSlice } from '../support/slices';

/** A definition with one `record.transaction` task whose result lands at `$.result`. */
function transaction(operations: readonly Record<string, unknown>[]): Record<string, unknown> {
  return {
    startAt: 'Do',
    states: { Do: { type: 'task', tool: 'record.transaction', parameters: { operations }, resultPath: '$.result', end: true } },
  };
}

async function recordCount(request: APIRequestContext, scratch: Scratch): Promise<number> {
  const list = await call(request, admin, 'GET', `/api/${scratch.name}?page[size]=1`);
  expect(list.status, show(list)).toBe(200);
  return (list.body.meta as { page: { total: number } }).page.total;
}

test.describe('P10.02 record.transaction', forSlice('p10/02'), () => {
  const flows: string[] = [];
  const scratches: Scratch[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of flows.splice(0).reverse()) await deleteFlow(request, admin, id);
    for (const scratch of scratches.splice(0)) await dropScratch(request, admin, scratch);
  });

  async function scratch(request: APIRequestContext, fields: readonly ScratchField[]): Promise<Scratch> {
    const made = await scratchCollection(request, admin, fields);
    scratches.push(made);
    return made;
  }

  async function run(request: APIRequestContext, definition: Record<string, unknown>): Promise<Resource> {
    const created = await createFlow(request, admin, { definition });
    flows.push(created.id);
    return finishedRun(request, admin, await launched(request, admin, created.id, {}));
  }

  test('the catalog lists record.transaction with its errors', async ({ request }) => {
    const result = await call(request, admin, 'GET', '/api/flow-tools?filter[key]=record.transaction');
    expect(result.status, show(result)).toBe(200);
    const [entry] = resourcesOf(result);
    expect(entry, show(result)).toBeDefined();
    expect(entry.attributes).toMatchObject({ key: 'record.transaction', kind: 'core', category: 'records' });
    expect(isRecord(entry.attributes.inputSchema)).toBe(true);
    expect(entry.attributes.errors as unknown[]).toEqual(expect.arrayContaining(['Record.Invalid', 'Record.Conflict', 'Record.Busy']));
  });

  test("a flow step writes N records in the step's transaction, a lid resolving in a later operation", async ({ request }) => {
    const target = await scratch(request, [
      { name: 'title', type: 'STRING' },
      { name: 'amount', type: 'INTEGER' },
    ]);
    const finished = await run(
      request,
      transaction([
        { op: 'add', collection: target.name, lid: 'a', attributes: { title: 'first', amount: 1 } },
        { op: 'add', collection: target.name, lid: 'b', attributes: { title: 'second' } },
        { op: 'update', collection: target.name, lid: 'a', attributes: { amount: 5 } },
      ]),
    );
    expect(finished.attributes.status, JSON.stringify(finished.attributes)).toBe('SUCCEEDED');
    const results = (outputOf(finished).result as { results: { id: string; attributes: Record<string, unknown> }[] }).results;
    expect(results).toHaveLength(3);
    expect(results[2]?.id).toBe(results[0]?.id);
    expect(results[2]?.attributes.amount).toBe(5);
    expect(await recordCount(request, target)).toBe(2);
  });

  test('one failed operation fails the step with every error in details, and nothing of the group is written', async ({ request }) => {
    const target = await scratch(request, [
      { name: 'title', type: 'STRING' },
      { name: 'amount', type: 'INTEGER' },
    ]);
    const finished = await run(
      request,
      transaction([
        { op: 'add', collection: target.name, attributes: { title: 'would be kept' } },
        { op: 'add', collection: target.name, attributes: { amount: 'x' } },
        { op: 'add', collection: target.name, attributes: { amount: 'y' } },
      ]),
    );
    expect(finished.attributes.status).toBe('FAILED');
    const error = finished.attributes.error as { name: string; details: { pointer?: string }[] };
    expect(error.name).toBe('Record.Invalid');
    expect(error.details.map((d) => d.pointer?.split('/').slice(0, 3).join('/'))).toEqual(['/operations/1', '/operations/2']);
    expect(await recordCount(request, target)).toBe(0);
  });
});
