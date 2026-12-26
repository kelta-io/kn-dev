/**
 * P10.04 `ledger.post` and `ledger.reverse` (spec: kn-dev/specs/p10/04-ledger.md R10, R14, R16-R19).
 *
 * Kelta Next only. Black-box through `/api/flows`, `/api/flow-runs` and the record routes of a
 * ledger collection. Status: written with the slice, not run here: CI's acceptance job runs it.
 * Environment: support/api.ts. The in-process proof with the real run engine is kn-core
 * `authz_it::record_tools::ledger_tools_post_and_reverse_in_a_step`.
 */
import { withCollectionPrefix } from '../../support/wire';
import { expect, test, type APIRequestContext } from '@playwright/test';

import { admin, call, resourcesOf, show, type Resource } from '../support/api';
import { createFlow, deleteFlow, finishedRun, launched, outputOf } from '../support/flows';
import { forSlice } from '../support/slices';

const FIELDS = [
  { name: 'account', type: 'STRING', required: true },
  { name: 'amount', type: 'MONEY', required: true, money: { currency: { mode: 'variable' } } },
  { name: 'effectiveOn', type: 'DATE', required: true },
];
const entry = (account: string, amount: string) => ({
  account,
  amount: { amount, currency: 'USD' },
  effectiveOn: '2026-12-01',
});

/** A definition with one task `tool` whose result lands at `$.result`. */
function task(tool: string, parameters: Record<string, unknown>): Record<string, unknown> {
  return { startAt: 'Do', states: { Do: { type: 'task', tool, parameters, resultPath: '$.result', end: true } } };
}

test.describe('P10.04 ledger flow tools', forSlice('p10/04'), () => {
  const flows: string[] = [];
  let ledger = '';

  test.beforeEach(async ({ request }) => {
    ledger = `led_${Date.now().toString(36)}`;
    const created = await withCollectionPrefix(ledger, (idPrefix) => call(request, admin, 'POST', '/api/collection-definitions', {
      data: {
        type: 'collection-definitions',
        attributes: {
          name: ledger,
          idPrefix,
          displayName: ledger,
          fields: FIELDS,
          flowAccess: 'write',
          ledger: { account: 'account', amount: 'amount', effectiveDate: 'effectiveOn', dimensions: [] },
        },
      },
    }));
    expect(created.status, show(created)).toBe(201);
  });

  test.afterEach(async ({ request }) => {
    for (const id of flows.splice(0).reverse()) await deleteFlow(request, admin, id);
    await call(request, admin, 'DELETE', `/api/collection-definitions/${ledger}?confirm=true`);
  });

  async function run(request: APIRequestContext, definition: Record<string, unknown>): Promise<Resource> {
    const created = await createFlow(request, admin, { definition });
    flows.push(created.id);
    return finishedRun(request, admin, await launched(request, admin, created.id, {}));
  }

  test('the catalog lists both tools with their errors', async ({ request }) => {
    for (const [key, error] of [
      ['ledger.post', 'Ledger.Unbalanced'],
      ['ledger.reverse', 'Ledger.AlreadyReversed'],
    ] as const) {
      const result = await call(request, admin, 'GET', `/api/flow-tools?filter[key]=${key}`);
      expect(result.status, show(result)).toBe(200);
      const [tool] = resourcesOf(result);
      expect(tool?.attributes).toMatchObject({ key, kind: 'core', category: 'records' });
      expect(tool?.attributes.errors as unknown[]).toEqual(expect.arrayContaining([error, 'Ledger.KeyConflict', 'Ledger.Busy']));
    }
  });

  test('ledger.post posts a group, replays by key, and an unbalanced group leaves nothing', async ({ request }) => {
    const parameters = { collection: ledger, postingKey: 'k1', entries: [entry('cash', '10.00'), entry('sales', '-10.00')] };
    const first = await run(request, task('ledger.post', parameters));
    expect(first.attributes.status, JSON.stringify(first.attributes)).toBe('SUCCEEDED');
    const posted = outputOf(first).result as { group: string; entryIds: string[]; replayed: boolean };
    expect(posted.entryIds).toHaveLength(2);
    expect(posted.replayed).toBe(false);

    const again = await run(request, task('ledger.post', parameters));
    expect(outputOf(again).result).toMatchObject({ group: posted.group, replayed: true });

    const conflict = await run(request, task('ledger.post', { ...parameters, entries: [entry('cash', '5.00'), entry('sales', '-5.00')] }));
    expect(conflict.attributes.status).toBe('FAILED');
    expect((conflict.attributes.error as { name: string }).name).toBe('Ledger.KeyConflict');

    const unbalanced = await run(
      request,
      task('ledger.post', { collection: ledger, postingKey: 'k2', entries: [entry('cash', '10.00'), entry('sales', '-9.00')] }),
    );
    expect((unbalanced.attributes.error as { name: string }).name).toBe('Ledger.Unbalanced');
    const list = await call(request, admin, 'GET', `/api/${ledger}?page[size]=1`);
    expect((list.body.meta as { page: { total: number } }).page.total).toBe(2);
  });

  test('ledger.reverse reverses a group once', async ({ request }) => {
    const first = await run(
      request,
      task('ledger.post', { collection: ledger, postingKey: 'k1', entries: [entry('cash', '10.00'), entry('sales', '-10.00')] }),
    );
    const group = (outputOf(first).result as { group: string }).group;
    const reversed = await run(request, task('ledger.reverse', { collection: ledger, postingKey: 'r1', group }));
    expect(reversed.attributes.status, JSON.stringify(reversed.attributes)).toBe('SUCCEEDED');
    expect(outputOf(reversed).result).toMatchObject({ reversed: group, replayed: false });
    const twice = await run(request, task('ledger.reverse', { collection: ledger, postingKey: 'r2', group }));
    expect((twice.attributes.error as { name: string }).name).toBe('Ledger.AlreadyReversed');
  });
});
