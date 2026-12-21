/** P8.25 R7: the per-record cap is ENTRY_LIMIT_REACHED (the tenant quota is core's unit test). */
import { expect, test } from '@playwright/test';
import { forSlice } from '../../support/slices';
import { removeTenantSettingValue, ownTenantId, writeTenantSettingValue } from '../../support/tenancy';
import { codes, createEntry, dropParent, note, parentWith, tenantA, type Parent } from '../../support/record-entries';

test.describe('P8.25 entry limits', forSlice('p8/25'), () => {
  let parent: Parent | undefined;
  test.afterEach(async ({ request }) => { await dropParent(request, parent); parent = undefined; });

  test('a record at entries.max-per-record takes no more', async ({ request }) => {
    const tenant = await ownTenantId(request, tenantA);
    const set = await writeTenantSettingValue(request, tenantA, tenant, 'entries.max-per-record', 2);
    expect([200, 201], JSON.stringify(set.body)).toContain(set.status);
    try {
      parent = await parentWith(request, ['note']);
      expect((await createEntry(request, tenantA, note(parent, 'one'))).status).toBe(201);
      expect((await createEntry(request, tenantA, note(parent, 'two'))).status).toBe(201);
      const third = await createEntry(request, tenantA, note(parent, 'three'));
      expect(third.status).toBe(422);
      expect(codes(third)).toContain('ENTRY_LIMIT_REACHED');
    } finally {
      await removeTenantSettingValue(request, tenantA, tenant, 'entries.max-per-record');
    }
  });
});
