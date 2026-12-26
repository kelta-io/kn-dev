/**
 * P10.04 — Ledger: append-only entries, balanced groups, idempotent postings and reversals (spec
 * p10/04 R1-R19). Written, not run locally (no stack): CI's acceptance job runs it. The cases
 * for balances (R20-R22), the flow tools (R19) and the setup page wait for the rest of the slice
 * (spec status line). Kelta Next suite. Environment: see ../support/collections.ts.
 */
import { withCollectionPrefix } from '../../support/wire';
import { expect, test } from '@playwright/test';
import { call, errorsOf, show, tenantA, uniqueName } from '../support/collections';
import { forSlice } from '../support/slices';

const FIELDS = [
  { name: 'account', type: 'STRING', required: true },
  { name: 'memo', type: 'STRING' },
  { name: 'amount', type: 'MONEY', required: true, money: { currency: { mode: 'variable' } } },
  { name: 'effectiveOn', type: 'DATE', required: true },
];
const entry = (account: string, amount: string, currency = 'USD') => ({
  account,
  amount: { amount, currency },
  effectiveOn: '2026-12-01',
});

test.describe('P10.04 ledger', forSlice('p10/04'), () => {
  let name = '';
  test.beforeEach(async ({ request }) => {
    name = uniqueName('acc_p1004');
    const created = await withCollectionPrefix(name, (idPrefix) => call(request, tenantA, 'POST', '/api/collection-definitions', {
      data: {
        type: 'collection-definitions',
        attributes: {
          name,
          idPrefix,
          displayName: name,
          fields: FIELDS,
          ledger: { account: 'account', amount: 'amount', effectiveDate: 'effectiveOn', dimensions: [] },
        },
      },
    }));
    expect(created.status, show(created)).toBe(201);
  });

  const post = (request: Parameters<typeof call>[0], key: string, entries: unknown[]) =>
    call(request, tenantA, 'POST', `/api/${name}/_postings`, {
      data: { type: 'ledger-postings', attributes: { postingKey: key, entries } },
    });

  test('a balanced group posts, an unbalanced one stores nothing, a zero amount is refused', async ({ request }) => {
    const bad = await post(request, 'k0', [entry('cash', '10.00'), entry('sales', '-9.00')]);
    expect(bad.status, show(bad)).toBe(409);
    expect(errorsOf(bad)[0]?.code).toBe('LEDGER_UNBALANCED');
    const zero = await post(request, 'k0', [entry('cash', '0.00'), entry('sales', '0.00')]);
    expect(zero.status, show(zero)).toBe(400);
    expect(errorsOf(zero)[0]?.code).toBe('ledgerZeroAmount');
    const list = await call(request, tenantA, 'GET', `/api/${name}`);
    expect((list.body.data as unknown[]).length).toBe(0);
    const ok = await post(request, 'k1', [entry('cash', '10.00'), entry('sales', '-10.00')]);
    expect(ok.status, show(ok)).toBe(201);
  });

  test('the same key replays, other content conflicts', async ({ request }) => {
    const entries = [entry('cash', '10.00'), entry('sales', '-10.00')];
    const first = await post(request, 'k1', entries);
    expect(first.status, show(first)).toBe(201);
    const again = await post(request, 'k1', entries);
    expect(again.status, show(again)).toBe(200);
    expect((again.body.data as { id: string }).id).toBe((first.body.data as { id: string }).id);
    const other = await post(request, 'k1', [entry('cash', '11.00'), entry('sales', '-11.00')]);
    expect(other.status, show(other)).toBe(409);
    expect(errorsOf(other)[0]?.code).toBe('LEDGER_KEY_CONFLICT');
  });

  test('an entry is never edited or deleted; a group is reversed once', async ({ request }) => {
    const posted = await post(request, 'k1', [entry('cash', '10.00'), entry('sales', '-10.00')]);
    expect(posted.status, show(posted)).toBe(201);
    const group = (posted.body.data as { id: string }).id;
    const [id] = (posted.body.data as { attributes: { entryIds: string[] } }).attributes.entryIds;
    const patch = await call(request, tenantA, 'PATCH', `/api/${name}/${id}`, {
      data: { type: name, id, attributes: { memo: 'x' } },
    });
    expect(patch.status, show(patch)).toBe(409);
    expect(errorsOf(patch)[0]?.code).toBe('LEDGER_APPEND_ONLY');
    const del = await call(request, tenantA, 'DELETE', `/api/${name}/${id}`);
    expect(errorsOf(del)[0]?.code).toBe('LEDGER_APPEND_ONLY');
    const reverse = (key: string) =>
      call(request, tenantA, 'POST', `/api/${name}/_reversals`, {
        data: { type: 'ledger-reversals', attributes: { postingKey: key, group } },
      });
    expect((await reverse('r1')).status).toBe(201);
    const twice = await reverse('r2');
    expect(twice.status, show(twice)).toBe(409);
    expect(errorsOf(twice)[0]?.code).toBe('LEDGER_ALREADY_REVERSED');
  });

  test('a seal rule on a ledger is refused', async ({ request }) => {
    const found = await call(request, tenantA, 'GET', `/api/collections?filter[name][eq]=${name}`);
    const id = (found.body.data as { id: string }[])[0]!.id;
    const seal = await call(request, tenantA, 'POST', '/api/seal-rules', {
      data: {
        type: 'seal-rules',
        attributes: { name: 'frozen', condition: 'true', operations: ['update'], allowedFields: [], errorMessage: 'x' },
        relationships: { collectionId: { data: { type: 'collections', id } } },
      },
    });
    expect(seal.status, show(seal)).toBe(400);
    expect(errorsOf(seal)[0]?.code).toBe('ledgerSealRule');
  });
});
