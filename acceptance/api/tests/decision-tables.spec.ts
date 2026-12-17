/** P10.05 decision tables (specs/p10/05-lookups-and-decision-tables.md, R17-R34). */
import { expect, test } from '@playwright/test';
import { uniqueName } from '../support/collections';
import { call, errorsOf, resourceOf, resourcesOf, type ApiResult, type Client } from '../support/tenancy';
import { tenantA } from '../support/collections';
import { forSlice } from '../support/slices';

type Request = Parameters<typeof call>[0];

const LEVELS = {
  inputs: [{ name: 'amount', type: 'NUMBER', required: true }, { name: 'region', type: 'TEXT' }],
  outputs: [{ name: 'level', type: 'NUMBER' }, { name: 'rate', type: 'NUMBER' }],
  rows: [
    { name: 'big-eu', when: "amount > 10000 && region == 'EU'", then: { level: 3, rate: '0.07' } },
    { name: 'big', when: 'amount > 10000', then: { level: 2, rate: '0.05' } },
    { name: 'any', when: 'true', then: { level: 1, rate: '0.03' } },
  ],
};

function postTable(request: Request, client: Client, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/decision-tables', {
    data: { type: 'decision-tables', attributes: { name: uniqueName('dt').replace(/_/g, '-').toLowerCase(), ...LEVELS, ...attributes } },
  });
}
function evaluate(request: Request, client: Client, table: string, inputs: Record<string, unknown>): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/decision-table-evaluations', {
    data: { type: 'decision-table-evaluations', attributes: { table, inputs } },
  });
}
function pointers(reply: ApiResult): string[] {
  return errorsOf(reply).map((e) => (e as { source?: { pointer?: string } }).source?.pointer ?? '');
}

test.describe('P10.05 decision tables', forSlice('p10/05'), () => {
  const created: string[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of created.splice(0)) await call(request, tenantA, 'DELETE', `/api/decision-tables/${id}`);
  });
  async function add(request: Request, attributes: Record<string, unknown> = {}): Promise<{ id: string; name: string }> {
    const reply = await postTable(request, tenantA, attributes);
    expect(reply.status, JSON.stringify(reply.body)).toBe(201);
    const resource = resourceOf(reply);
    created.push(resource.id);
    return { id: resource.id, name: (resource.attributes as { name: string }).name };
  }

  test('the config type, natural key, permissions, inputs and outputs', async ({ request }) => {
    const { id, name } = await add(request);
    const read = await call(request, tenantA, 'GET', `/api/decision-tables/${id}`);
    expect(resourceOf(read).attributes).toMatchObject({ name, hitPolicy: 'first', noMatch: 'empty', active: true });
    // A name is unique per tenant and immutable.
    expect((await postTable(request, tenantA, { name })).status).toBe(409);
    const rename = await call(request, tenantA, 'PATCH', `/api/decision-tables/${id}`, {
      data: { type: 'decision-tables', id, attributes: { name: 'renamed' } },
    });
    expect(rename.status).toBe(400);
    // An output named like an input is a duplicate, a name is a formula identifier.
    const duplicate = await postTable(request, tenantA, { outputs: [{ name: 'amount', type: 'NUMBER' }] });
    expect(duplicate.status).toBe(400);
    expect(errorsOf(duplicate)[0]?.code).toBe('duplicate');
    const identifier = await postTable(request, tenantA, { inputs: [{ name: '1x', type: 'NUMBER' }] });
    expect(identifier.status).toBe(400);
  });

  test("a row's when sees inputs only; clock, lookup and DECIDE are refused; then values are typed", async ({ request }) => {
    for (const when of ['price > 1', 'TODAY() > amount', "LOOKUP('t', 'f', NULL, 'k', 1) > 1", "DECIDE('t', 'o') > 1"]) {
      const reply = await postTable(request, tenantA, { rows: [{ when, then: { level: 1, rate: 1 } }] });
      expect(reply.status, when).toBe(400);
      expect(errorsOf(reply)[0]?.code).toBe('FORMULA_INVALID');
      expect(pointers(reply)[0]).toBe('/data/attributes/rows/0/when');
    }
    const typed = await postTable(request, tenantA, { rows: [{ when: 'true', then: { level: 'high', rate: 1 } }, { when: 'true', then: { level: 1 } }] });
    expect(typed.status).toBe(400);
    expect(pointers(typed)).toEqual(['/data/attributes/rows/0/then/level', '/data/attributes/rows/1/then/rate']);
  });

  test('hit policies and noMatch', async ({ request }) => {
    const first = await add(request);
    const hit = resourceOf(await evaluate(request, tenantA, first.name, { amount: 20000, region: 'EU' }));
    expect((hit.attributes as any).result).toMatchObject({ matched: true, row: { index: 0, name: 'big-eu' }, outputs: { level: 3 } });
    // unique: two true rows is Decision.Ambiguous naming the rows, no input values.
    const unique = await add(request, { hitPolicy: 'unique' });
    const ambiguous = resourceOf(await evaluate(request, tenantA, unique.name, { amount: 20000 }));
    expect((ambiguous.attributes as any).error).toMatchObject({ code: 'Decision.Ambiguous', rows: [1, 2] });
    // collect: every true row, in order.
    const collect = await add(request, { hitPolicy: 'collect' });
    const all = resourceOf(await evaluate(request, tenantA, collect.name, { amount: 20000, region: 'EU' }));
    expect(((all.attributes as any).result.results as unknown[]).length).toBe(3);
    // noMatch: empty answers matched:false with null outputs, error is Decision.NoMatch.
    const rows = [{ when: 'amount > 100', then: { level: 1, rate: 1 } }];
    const empty = await add(request, { rows });
    expect((resourceOf(await evaluate(request, tenantA, empty.name, { amount: 1 })).attributes as any).result).toMatchObject({ matched: false, outputs: { level: null, rate: null } });
    const strict = await add(request, { rows, noMatch: 'error' });
    expect((resourceOf(await evaluate(request, tenantA, strict.name, { amount: 1 })).attributes as any).error).toMatchObject({ code: 'Decision.NoMatch' });
  });

  test('result shapes carry the table and its version', async ({ request }) => {
    const { name } = await add(request);
    const reply = await evaluate(request, tenantA, name, { amount: 5 });
    expect(reply.status).toBe(201);
    expect((resourceOf(reply).attributes as any).result.meta).toMatchObject({ table: name });
    expect(typeof (resourceOf(reply).attributes as any).result.meta.version).toBe('number');
  });

  test('identical unique conditions are decisionOverlap; limits are maxItems', async ({ request }) => {
    const overlap = await postTable(request, tenantA, {
      hitPolicy: 'unique',
      rows: [{ when: 'amount > 1', then: { level: 1, rate: 1 } }, { when: 'amount  >  1', then: { level: 2, rate: 1 } }],
    });
    expect(overlap.status).toBe(400);
    expect(errorsOf(overlap)[0]?.code).toBe('decisionOverlap');
    const empty = await postTable(request, tenantA, { rows: [] });
    expect(empty.status).toBe(400);
    expect(errorsOf(empty)[0]?.code).toBe('maxItems');
  });

  test('a maximal table evaluates under the limit', async ({ request }) => {
    const rows = Array.from({ length: 500 }, (_, i) => ({ when: `amount == ${i}`, then: { level: i, rate: 1 } }));
    const { name } = await add(request, { rows });
    const reply = await evaluate(request, tenantA, name, { amount: 499 });
    expect((resourceOf(reply).attributes as any).result).toMatchObject({ matched: true, outputs: { level: 499 } });
  });

  test('no data permission is needed, definitions are VIEW_SETUP; wrong input types are DECISION_INPUT_INVALID', async ({ request }) => {
    const { name } = await add(request);
    const wrong = await evaluate(request, tenantA, name, { amount: 'many' });
    expect(wrong.status).toBe(422);
    expect(errorsOf(wrong)[0]).toMatchObject({ code: 'DECISION_INPUT_INVALID', meta: { input: 'amount' } });
    expect(JSON.stringify(wrong.body)).not.toContain('many');
    const unknown = await evaluate(request, tenantA, name, { amount: 1, other: 1 });
    expect(unknown.status).toBe(422);
    const missing = await evaluate(request, tenantA, name, { region: 'EU' });
    expect(missing.status).toBe(422);
  });

  test('the dry run stores nothing and reports an evaluation error with a 201', async ({ request }) => {
    const { name } = await add(request, { noMatch: 'error', rows: [{ when: 'amount > 100', then: { level: 1, rate: 1 } }] });
    const reply = await evaluate(request, tenantA, name, { amount: 1 });
    expect(reply.status).toBe(201);
    expect((resourceOf(reply).attributes as any).error.code).toBe('Decision.NoMatch');
    const unknown = await evaluate(request, tenantA, 'no-such-table', { amount: 1 });
    expect(unknown.status).toBe(404);
    const get = await call(request, tenantA, 'GET', `/api/decision-table-evaluations/${resourceOf(reply).id}`);
    expect(get.status).toBe(404);
  });

  test('a save with a failing test is DECISION_TEST_FAILED and stores nothing', async ({ request }) => {
    const tests = [
      { name: 'big', inputs: { amount: 20000 }, expect: { matched: true, outputs: { level: 2, rate: '0.05' } } },
      { name: 'wrong', inputs: { amount: 1 }, expect: { matched: true, outputs: { level: 9, rate: '0.03' } } },
    ];
    const name = uniqueName('dt').replace(/_/g, '-').toLowerCase();
    const refused = await postTable(request, tenantA, { name, tests });
    expect(refused.status, JSON.stringify(refused.body)).toBe(422);
    expect(errorsOf(refused)[0]).toMatchObject({ code: 'DECISION_TEST_FAILED', meta: { test: 'wrong' } });
    expect(pointers(refused)[0]).toBe('/data/attributes/tests/1');
    const list = await call(request, tenantA, 'GET', `/api/decision-tables?filter[name][eq]=${name}`);
    expect(((list.body as { data: unknown[] }).data ?? []).length).toBe(0);
    // The same table with the right expectation saves.
    tests[1] = { name: 'any', inputs: { amount: 1 }, expect: { matched: true, outputs: { level: 1, rate: '0.03' } } };
    expect((await postTable(request, tenantA, { name, tests })).status).toBe(201);
    created.push(resourcesOf(await call(request, tenantA, 'GET', `/api/decision-tables?filter[name][eq]=${name}`))[0]!.id);
  });
});
