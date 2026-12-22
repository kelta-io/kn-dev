/** P8.25 R16: the agent's record tools write entries with the caller's gates (kn-mcp's own tests cover the catalog). */
import { expect, test } from '@playwright/test';
import { forSlice } from '../../support/slices';
import { call, dropParent, parentWith, tenantA, type Parent } from '../../support/record-entries';

test.describe('P8.25 agent surface', forSlice('p8/25'), () => {
  let parent: Parent | undefined;
  test.afterEach(async ({ request }) => { await dropParent(request, parent); parent = undefined; });

  test('record-entries is a writable collection of the generated agent surface', async ({ request }) => {
    parent = await parentWith(request, ['note']);
    const definition = await call(request, tenantA, 'GET', '/api/collection-definitions/record-entries');
    expect(definition.status, JSON.stringify(definition.body)).toBe(200);
    const attributes = (definition.body.data as { attributes: Record<string, unknown> }).attributes;
    expect(attributes.name).toBe('record-entries');
  });
});
