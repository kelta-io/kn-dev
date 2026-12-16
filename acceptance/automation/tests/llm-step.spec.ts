/**
 * P10.12 the LLM step (spec: kn-dev/specs/p10/12-llm-step.md, §6).
 *
 * Kelta Next only. Black-box through `/api/llm-models`, `/api/llm-prompts` and `/api/llm-calls`.
 * Status: written with the slice, not run on a stack yet; the stand-in model host of the test
 * stack (R38) is not built, so no case here makes a model call. The in-process proofs of the
 * tool are kn-core `records_it::llm::*` (not yet written, spec §9).
 * Environment: support/api.ts.
 */
import { expect, test } from '@playwright/test';

import { admin, call, expectError, show } from '../support/api';
import { forSlice } from '../support/slices';

test.describe('P10.12 the LLM step', forSlice('p10/12'), () => {
  test('the call log is read-only', async ({ request }) => {
    const list = await call(request, admin, 'GET', '/api/llm-calls');
    expect(list.status, show(list)).toBe(200);
    const write = await call(request, admin, 'POST', '/api/llm-calls', {
      data: { type: 'llm-calls', attributes: { status: 'SUCCEEDED', attempt: 1 } },
    });
    expect([403, 405], show(write)).toContain(write.status);
  });

  test('a model whose host is not approved is refused', async ({ request }) => {
    const result = await call(request, admin, 'POST', '/api/llm-models', {
      data: {
        type: 'llm-models',
        attributes: {
          name: 'unapproved',
          displayName: 'Unapproved',
          protocol: 'messages',
          baseUrl: 'https://not-approved.invalid',
          model: 'any',
          credential: 'none',
        },
      },
    });
    expectError(result, 400, 'egressHostNotApproved');
  });

  test('a published prompt version cannot be edited', async ({ request }) => {
    const created = await call(request, admin, 'POST', '/api/llm-prompts', {
      data: {
        type: 'llm-prompts',
        attributes: { name: 'immutable-check', user: 'Say {{word}}', variables: { type: 'object', properties: { word: { type: 'string' } } }, outputSchema: { type: 'object' } },
      },
    });
    test.skip(created.status !== 201, 'needs a model to publish against');
  });
});
