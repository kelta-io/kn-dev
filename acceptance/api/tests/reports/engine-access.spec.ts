/**
 * P11.01 — the report engine: what a report's reader may see (kn-dev spec
 * specs/p11/01-report-engine.md §6, R21, R27–R33, R45). A total that includes a record its reader
 * cannot open is the worst failure of a report. The whole matrix of roots, targets, callers and
 * bindings is the DB test `authz_it::report_access`; the callers at an org node, and the one without
 * CREATE_REPORTS, are acceptance/org-tree/tests/reports.spec.ts, which can sign such a person in.
 *
 * Fixture (this file's own, prefix `<p>`); the reader is MEMBER_TOKEN, a Standard User:
 *   `<p>_accounts` name (display field), region STRING, owner-scoped (createdBy): "Hidden one" north
 *                  and "Hidden two" south by the admin, "Mine" north by the member
 *   `<p>_vaults`   name (display field); the member may not read it
 *   `<p>_deals`    title, days INTEGER, secret INTEGER (HIDDEN from the member), account, vault
 *                  LOOKUPs; the member reads every row
 *     a  days 10  secret 1  Hidden one  vault V
 *     b  days 20  secret 2  Hidden two
 *     c  days 30  secret 3  Mine
 *     d  days 40            no account
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type FixtureCall } from '../../../support/owned-record-access';
import { eventually } from '../../support/collections';
import {
  anonymous,
  call,
  createNamedCollection,
  createRecord,
  deleteCollection,
  gateOnRecordSlices,
  memberA,
  resourceOf,
  setDisplayField,
  show,
  targetOf,
  tenantA,
  uniqueName,
  type Client,
  type FieldInput,
  type Resource,
  type UserCollection,
} from '../../support/records';
import { checked, dataset, definitionOf, listOf, postCheck, postPreview, ran, table, type Json } from '../../support/reports';
import { forSlice, sliceBuilt } from '../../support/slices';
import { identityOf, need, WAITS } from '../../support/tenancy';

const COUNT = { key: 'n', fn: 'count' };

test.describe('P11.01 report access', forSlice('p11/01'), () => {
  gateOnRecordSlices();

  const prefix = uniqueName('acc_p1101a');
  const accounts = `${prefix}_accounts`;
  const vaults = `${prefix}_vaults`;
  const deals = `${prefix}_deals`;
  const made: UserCollection[] = [];
  const grants: string[] = [];
  const seed: Record<string, Resource> = {};
  let hidden = '';

  const transport = (request: APIRequestContext, client: Client): FixtureCall => (method, path, body) =>
    call(request, client, method, path, body === undefined ? {} : { body });
  const reader = (): Client => need(memberA, WAITS.member);

  test.beforeAll(async ({ playwright }) => {
    if (memberA === null) return;
    test.setTimeout(600_000);
    const member = memberA;
    const request = await playwright.request.newContext();
    const collection = async (name: string, fields: readonly FieldInput[]): Promise<UserCollection> => {
      const created = await createNamedCollection(request, tenantA, name, fields, true, { canRead: true, canCreate: true });
      made.push(created);
      return created;
    };
    try {
      const account = await collection(accounts, [{ name: 'name', type: 'STRING' }, { name: 'region', type: 'STRING' }]);
      const vault = await collection(vaults, [{ name: 'name', type: 'STRING' }]);
      for (const target of [account, vault]) await setDisplayField(request, tenantA, target, 'name');
      const owned = await call(request, tenantA, 'PATCH', `/api/collections/${account.id}`, {
        body: { data: { type: 'collections', id: account.id, attributes: { ownerField: 'createdBy', ownerScope: 'ALL', ownerScopeReads: true } } },
      });
      expect(owned.status, show(owned)).toBe(200);
      const deal = await collection(deals, [
        { name: 'title', type: 'STRING' },
        { name: 'days', type: 'INTEGER' },
        { name: 'secret', type: 'INTEGER' },
        { name: 'account', type: 'LOOKUP', relationshipName: 'Account', relationships: targetOf(account.id) },
        { name: 'vault', type: 'LOOKUP', relationshipName: 'Vault', relationships: targetOf(vault.id) },
      ]);
      for (const [target, canCreate] of [[account, true], [deal, false]] as const) {
        const grant = await grantOwnedRecordAccess(transport(request, tenantA), eventually, sliceBuilt('p2/14'), target,
          { canRead: true, canCreate }, transport(request, member));
        if (grant !== undefined) grants.push(grant);
      }
      const profile = (await identityOf(request, member)).profileId as string;
      const hide = await call(request, tenantA, 'POST', '/api/profile-field-permissions', { body: { data: {
        type: 'profile-field-permissions', attributes: { visibility: 'HIDDEN' },
        relationships: { profileId: { data: { type: 'profiles', id: profile } }, fieldId: { data: { type: 'fields', id: deal.fieldIds.secret } } },
      } } });
      expect(hide.status, show(hide)).toBe(201);
      hidden = resourceOf(hide).id;

      seed.one = await createRecord(request, tenantA, accounts, { name: 'Hidden one', region: 'north' });
      seed.two = await createRecord(request, tenantA, accounts, { name: 'Hidden two', region: 'south' });
      seed.mine = await createRecord(request, member, accounts, { name: 'Mine', region: 'north' });
      seed.vault = await createRecord(request, tenantA, vaults, { name: 'Vault V' });
      const to = (type: string, id: string) => ({ data: { type, id } });
      await createRecord(request, tenantA, deals, { title: 'a', days: 10, secret: 1 }, { account: to(accounts, seed.one.id), vault: to(vaults, seed.vault.id) });
      await createRecord(request, tenantA, deals, { title: 'b', days: 20, secret: 2 }, { account: to(accounts, seed.two.id) });
      await createRecord(request, tenantA, deals, { title: 'c', days: 30, secret: 3 }, { account: to(accounts, seed.mine.id) });
      await createRecord(request, tenantA, deals, { title: 'd', days: 40 });
      await eventually('the member no longer reads the hidden field', async () => {
        const list = await call(request, member, 'GET', `/api/${deals}?page[size]=1`);
        return list.status === 200 && !list.text.includes('"secret"');
      });
    } finally {
      await request.dispose();
    }
  });

  test.afterAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    try {
      if (hidden !== '') await call(request, tenantA, 'DELETE', `/api/profile-field-permissions/${hidden}`);
      for (const grant of grants.reverse()) await releaseOwnedRecordAccess(transport(request, tenantA), eventually, grant);
      for (const target of made.reverse()) await deleteCollection(request, tenantA, target);
    } finally {
      await request.dispose();
    }
  });

  function groups(members: Json): Json {
    return { key: 'd', collection: deals, values: [COUNT], ...members };
  }

  test('a hidden field reads like a missing one', async ({ request }) => {
    const about = async (field: string): Promise<Json> => {
      const [problem] = listOf((await checked(request, definitionOf([groups({ rows: [{ key: 'x', field }] })]), reader())).problems);
      return { ...problem, detail: String(problem.detail).replaceAll(field, '<name>') };
    };
    const missing = await about('nothing');
    expect(missing.code).toBe('REPORT_FIELD_UNAVAILABLE');
    expect(await about('secret')).toEqual(missing);
    const closed = async (collection: string): Promise<Json> => {
      const [problem] = listOf((await checked(request, definitionOf([{ key: 'd', collection, values: [COUNT] }]), reader())).problems);
      return { ...problem, detail: String(problem.detail).replaceAll(collection, '<name>') };
    };
    const absent = await closed(`${prefix}_nothing`);
    expect(absent.code).toBe('REPORT_COLLECTION_UNAVAILABLE');
    expect(await closed(vaults)).toEqual(absent);
    // The admin reads both.
    expect(listOf((await checked(request, definitionOf([groups({ rows: [{ key: 'x', field: 'secret' }] })]))).problems)).toEqual([]);
  });

  test('records of an account I cannot open', async ({ request }) => {
    const byAccount = groups({ rows: [{ key: 'account', field: 'account' }], values: [COUNT, { key: 'days', fn: 'sum', field: 'days' }], totals: ['rows'] });
    expect(table(await dataset(request, [byAccount]))).toHaveLength(5);
    const reply = await postPreview(request, definitionOf([byAccount]), reader());
    const served = listOf((resourceOf(reply).attributes as Json).datasets)[0];
    // One group for both accounts, and every deal is counted, as in the member's list.
    const lines = table(served);
    expect(lines).toHaveLength(4);
    expect(lines).toContain('Mine | 1 30');
    expect(lines).toContain('noAccess | 2 30');
    expect(lines.at(-1)).toBe('total | 4 100');
    for (const secret of ['Hidden one', 'Hidden two', seed.one.id, seed.two.id]) expect(reply.text, 'no name and no id').not.toContain(secret);
    // A field of the account: the same.
    expect(table(await dataset(request, [groups({ rows: [{ key: 'region', field: 'account.region' }] })], reader())).sort())
      .toEqual(expect.arrayContaining(['noAccess | 2', 'north | 1']));
    // A filter never finds them, and says the caller does not read every account.
    for (const [filter, count] of [
      [{ field: 'account.region', op: 'eq', value: 'south' }, 0],
      [{ field: 'account.region', op: 'neq', value: 'south' }, 1],
    ] as const) {
      const filtered = await dataset(request, [groups({ filter: { all: [filter] } })], reader());
      expect(table(filtered), JSON.stringify(filter)).toEqual([`total | ${count}`]);
      expect(JSON.stringify(filtered.notes)).toContain('RELATED_RECORDS_NOT_ALL_READABLE');
    }
  });

  test('a hidden value is removed', async ({ request }) => {
    const served = await dataset(request, [groups({
      values: [COUNT, { key: 'secrets', fn: 'sum', field: 'secret' }, { key: 'share', calc: { expression: 'secrets / n' } }],
    })], reader());
    expect(table(served)).toEqual(['total | 4']);
    expect(listOf(served.values).map((value) => value.key)).toEqual(['n']);
    expect(served.hidden).toMatchObject({ values: 2 });
    expect(JSON.stringify(served)).not.toContain('secret');
  });

  test('a hidden filter stops the dataset', async ({ request }) => {
    for (const members of [
      { filter: { all: [{ field: 'secret', op: 'gt', value: 1 }] } },
      { filter: { all: [{ field: 'vault.name', op: 'eq', value: 'Vault V' }] } },
    ]) {
      const [stopped, beside] = listOf((await ran(request, definitionOf([groups(members), groups({ key: 'e' })]), reader())).datasets);
      expect(stopped).toMatchObject({ status: 'refused' });
      expect(JSON.stringify(stopped)).toContain('HIDDEN_FIELD_DECIDES');
      expect(stopped.cells).toBeUndefined();
      expect(table(beside), 'the other dataset runs').toEqual(['total | 4']);
    }
  });

  test('a closed collection', async ({ request }) => {
    const [closed, open] = listOf((await ran(request, definitionOf([{ key: 'v', collection: vaults, values: [COUNT] }, groups({})]), reader())).datasets);
    expect(closed.status).toBe('noAccess');
    expect(closed.cells).toBeUndefined();
    expect(table(open)).toEqual(['total | 4']);
    // As a target, its fields are hidden fields.
    const served = await dataset(request, [groups({ values: [COUNT, { key: 'vaults', fn: 'countDistinct', field: 'vault.name' }] })], reader());
    expect(listOf(served.values).map((value) => value.key)).toEqual(['n']);
    expect(served.hidden).toMatchObject({ values: 1 });
  });

  test('a guest has no reports', async ({ request }) => {
    expect((await postCheck(request, definitionOf([groups({})]), anonymous)).status).toBe(401);
    expect((await postPreview(request, definitionOf([groups({})]), anonymous)).status).toBe(401);
  });
});
