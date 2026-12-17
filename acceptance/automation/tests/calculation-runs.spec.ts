/**
 * P10.06 calculation runs (spec: kn-dev/specs/p10/06-calculation-runs.md, §6).
 *
 * Kelta Next only. Black-box through `/api/calculation-kinds` and `/api/calculation-runs`.
 * Status: written with the slice, not run on a stack yet; every case skips until slice p10/06 is
 * built on a stack. The cases here need no installed module: a run of a kind with an engine needs
 * a calculator module in the stack (the in-process proofs are kn-core `authz_it::calculations` and
 * `authz_it::module_installs::wasm::a_wasm_calculator_of_an_installed_module_computes_a_run`).
 * Environment: support/api.ts.
 */
import { expect, test } from '@playwright/test';

import { admin, call, expectError, member, need, resourcesOf, show } from '../support/api';
import { forSlice } from '../support/slices';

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

  test('a member without RUN_CALCULATIONS cannot start a run', async ({ request }) => {
    const result = await call(request, need(member, 'needs MEMBER_TOKEN'), 'POST', '/api/calculation-runs', {
      data: { type: 'calculation-runs', attributes: { kind: 'x', key: 'k', subjects: { ids: [] } } },
    });
    expect([403, 404], show(result)).toContain(result.status);
  });
});
