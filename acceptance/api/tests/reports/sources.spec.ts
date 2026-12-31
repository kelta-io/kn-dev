/**
 * P11.03 — the source card of a collection: what a report can use of it, as the caller (kn-dev spec
 * specs/p11/03-ai.md §6, R2, R3). No model is involved.
 *
 * Fixture (this file's own, prefix `<p>`): `<p>_accounts` name, region STRING; `<p>_deals` title,
 * days INTEGER, closedOn DATE, secret INTEGER (HIDDEN from the member), account
 * LOOKUP; `<p>_vaults`, which the member may not read.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type FixtureCall } from '../../../support/owned-record-access';
import { eventually } from '../../support/collections';
import { call, createNamedCollection, deleteCollection, gateOnRecordSlices, memberA, resourceOf, show, targetOf, tenantA, uniqueName, type Client, type UserCollection } from '../../support/records';
import { checked, definitionOf, listOf, type Json } from '../../support/reports';
import { codeOf } from '../../support/saved-reports';
import { forSlice, sliceBuilt } from '../../support/slices';
import { identityOf, need, WAITS } from '../../support/tenancy';

test.describe('P11.03 report sources', forSlice('p11/03'), () => {
  gateOnRecordSlices();

  const p = uniqueName('acc_p1103r');
  const made: UserCollection[] = [];
  const grants: string[] = [];
  let hidden = '';

  const transport = (request: APIRequestContext, client: Client): FixtureCall => (method, path, body) =>
    call(request, client, method, path, body === undefined ? {} : { body });

  test.beforeAll(async ({ request }) => {
    test.setTimeout(300_000);
    const accounts = await createNamedCollection(request, tenantA, `${p}_accounts`, [{ name: 'name', type: 'STRING' }, { name: 'region', type: 'STRING' }], true, { canRead: true });
    made.push(accounts);
    const deals = await createNamedCollection(request, tenantA, `${p}_deals`, [
      { name: 'title', type: 'STRING' }, { name: 'days', type: 'INTEGER' }, { name: 'closedOn', type: 'DATE' }, { name: 'secret', type: 'INTEGER' },
      { name: 'account', type: 'LOOKUP', relationshipName: 'Account', relationships: targetOf(accounts.id) },
    ], true, { canRead: true });
    made.unshift(deals);
    made.push(await createNamedCollection(request, tenantA, `${p}_vaults`, [{ name: 'name', type: 'STRING' }]));
    if (memberA === null) return;
    for (const collection of [accounts, deals]) {
      const grant = await grantOwnedRecordAccess(transport(request, tenantA), eventually, sliceBuilt('p2/14'), collection, { canRead: true }, transport(request, memberA));
      if (grant !== undefined) grants.push(grant);
    }
    const { profileId } = await identityOf(request, memberA);
    const hide = await call(request, tenantA, 'POST', '/api/profile-field-permissions', { body: { data: {
      type: 'profile-field-permissions', attributes: { visibility: 'HIDDEN' },
      relationships: { profileId: { data: { type: 'profiles', id: profileId } }, fieldId: { data: { type: 'fields', id: deals.fieldIds.secret } } },
    } } });
    expect(hide.status, show(hide)).toBe(201);
    hidden = resourceOf(hide).id;
  });

  test.afterAll(async ({ request }) => {
    if (hidden !== '') await call(request, tenantA, 'DELETE', `/api/profile-field-permissions/${hidden}`);
    for (const grant of grants) await releaseOwnedRecordAccess(transport(request, tenantA), eventually, grant);
    for (const collection of made) await deleteCollection(request, tenantA, collection);
  });

  test('only what I can use', async ({ request }) => {
    const reader = need(memberA, WAITS.member);
    const card = async (client: Client): Promise<Json> => {
      const got = await call(request, client, 'GET', `/api/report-sources/${p}_deals`);
      expect(got.status, show(got)).toBe(200);
      expect(resourceOf(got).type).toBe('report-sources');
      return resourceOf(got).attributes;
    };
    const paths = async (client: Client): Promise<unknown[]> => listOf((await card(client)).fields).map(({ path }) => path);
    expect(await paths(tenantA)).toContain('secret');
    await eventually('the hidden field is gone', async () => !(await paths(reader)).includes('secret'));
    const own = await card(reader);
    expect(await paths(reader)).toEqual(expect.arrayContaining(['title', 'days', 'closedOn', 'account', 'account.region']));
    expect(own.dateFields).toContain('closedOn');
    // Everything a card offers as a key can be one, and as a value too: the checker agrees.
    for (const field of listOf(own.fields)) {
      const use = field.use as string[];
      const rows = use.includes('key') ? [{ key: 'k', field: field.path, ...(['date', 'datetime'].includes(String(field.type)) ? { bucket: 'month' } : {}) }] : [];
      const values = [{ key: 'n', fn: 'count' }, ...(use.includes('value') ? [{ key: 'v', fn: ['number', 'money'].includes(String(field.type)) ? 'max' : 'countDistinct', field: field.path }] : [])];
      const answer = await checked(request, definitionOf([{ key: 'd', collection: `${p}_deals`, rows, values }]), reader);
      expect(answer.valid, `${String(field.path)}: ${JSON.stringify(answer.problems)}`).toBe(true);
    }
    // One they cannot read, and one there is none of, are the same answer.
    for (const name of [`${p}_vaults`, `${p}_nothing`]) {
      const refused = await call(request, reader, 'GET', `/api/report-sources/${name}`);
      expect([refused.status, codeOf(refused)], show(refused)).toEqual([404, 'COLLECTION_NOT_FOUND']);
    }
    expect((await call(request, tenantA, 'GET', `/api/report-sources/${p}_vaults`)).status).toBe(200);
  });
});
