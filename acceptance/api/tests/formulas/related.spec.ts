/**
 * P8.40 §2 H, formulas that read through a relationship (specs/p8/40-field-binder.md R41–R53).
 * Kelta Next only; every case waits for the slice (`forSlice('p8/40')`). No mocked replies.
 *
 * Fixture (per case): `<accounts>` with `name` and `region` STRING; `<deals>` with `name` STRING,
 * `account` LOOKUP to `<accounts>` and the FORMULA fields `region` (`account.region`) and `unused`
 * (`IF(true, 'x', account.region)`). The access cases grant the member's profile their own access,
 * and take unreadable rows from an owner scope on `<accounts>`: the member reads only its own.
 */
import { expect, test } from '@playwright/test';
import { createUserCollection, definitionOf, deleteCollection, postField, relationTo, targetOf, tenantA, uniqueName, type UserCollection } from '../../support/collections';
import { createRecord, patchRecord, postRecord } from '../../support/records';
import { forSlice } from '../../support/slices';
import { withCollectionPrefix } from '../../../support/wire';
import { call, errorsOf, identityOf, member, resourceOf, resourcesOf, type ApiResult } from '../../support/tenancy';

type Request = Parameters<typeof createUserCollection>[0];
type Json = Record<string, unknown>;
const ACCESS = { recordAccess: { canRead: true, canCreate: true, canEdit: true, canDelete: true } };
const text = (expression: string) => ({ expression, returnType: 'TEXT' });

/** The formula diagnostics an answer carries, as text. */
const said = (reply: ApiResult) => JSON.stringify(reply.body);

test.describe('P8.40 formulas over related records', forSlice('p8/40'), () => {
  let accounts: UserCollection;
  let deals: UserCollection;

  const account = async (request: Request, region: string, client = tenantA) => {
    const made = await postRecord(request, client, accounts.name, { name: uniqueName('account'), region });
    expect(made.status, said(made)).toBe(201);
    return resourceOf(made).id;
  };
  const about = (id: string | null) => (id === null ? undefined : { account: relationTo(accounts.name, id) });
  const deal = async (request: Request, id: string | null) =>
    (await createRecord(request, tenantA, deals.name, { name: uniqueName('deal') }, about(id))).id;
  const read = async (request: Request, id: string, client = tenantA) => {
    const reply = await call(request, client, 'GET', `/api/${deals.name}/${id}`);
    expect(reply.status, said(reply)).toBe(200);
    return resourceOf(reply) as { attributes: Json; meta?: { formulaErrors?: Record<string, { code: string }> } };
  };
  const check = (request: Request, expression: string, extra: Json = {}, client = tenantA) =>
    call(request, client, 'POST', '/api/formula-checks', { data: { type: 'formula-checks',
      attributes: { expression, returnType: 'TEXT', ...extra },
      relationships: { collectionId: { data: { type: 'collections', id: deals.id } } } } });
  const rule = async (request: Request, errorConditionFormula: string) => {
    const made = await call(request, tenantA, 'POST', '/api/validation-rules', { data: { type: 'validation-rules',
      attributes: { name: uniqueName('region'), errorConditionFormula, errorMessage: 'Not in the south' },
      relationships: { collectionId: { data: { type: 'collections', id: deals.id } } } } });
    expect(made.status, said(made)).toBe(201);
  };

  test.beforeEach(async ({ request }) => {
    accounts = await createUserCollection(request, tenantA, [
      { name: 'name', type: 'STRING' },
      { name: 'region', type: 'STRING' },
    ], { name: uniqueName('acc_p840_a') }, ACCESS);
    deals = await createUserCollection(request, tenantA, [
      { name: 'name', type: 'STRING' },
      { name: 'account', type: 'LOOKUP', relationships: targetOf(accounts.id) },
      { name: 'region', type: 'FORMULA', formula: text('account.region') },
      { name: 'unused', type: 'FORMULA', formula: text("IF(true, 'x', account.region)") },
    ], { name: uniqueName('acc_p840_d') }, ACCESS);
  });
  test.afterEach(async ({ request }) => {
    // The formulas hold the accounts' field (409 IN_USE): the deals go first.
    if (deals) await deleteCollection(request, tenantA, deals);
    if (accounts) await deleteCollection(request, tenantA, accounts);
  });

  /** Lets the member read and write `<deals>`, and `<accounts>` too unless `readsAccounts` is false. */
  async function grantMember(request: Request, readsAccounts = true): Promise<string> {
    expect(member, 'selected milestone requires MEMBER_TOKEN').not.toBeNull();
    const profile = (await identityOf(request, member!)).profileId;
    expect(profile, 'the member has a profile').not.toBeNull();
    for (const collection of readsAccounts ? [deals, accounts] : [deals]) {
      const access = await call(request, tenantA, 'POST', '/api/profile-object-permissions', { data: { type: 'profile-object-permissions',
        attributes: { canCreate: true, canRead: true, canEdit: true, canDelete: false },
        relationships: { profileId: { data: { type: 'profiles', id: profile } }, collectionId: { data: { type: 'collections', id: collection.id } } } } });
      expect(access.status, said(access)).toBe(201);
      await expect.poll(async () => (await call(request, member!, 'GET', `/api/${collection.name}`)).status, { timeout: 15_000 }).toBe(200);
    }
    return String(profile);
  }

  /** Each caller reads only the accounts it created. */
  async function ownRowsOnly(request: Request, theirs: string): Promise<void> {
    const scoped = await call(request, tenantA, 'PATCH', `/api/collections/${accounts.id}`, { data: { type: 'collections', id: accounts.id,
      attributes: { ownerField: 'createdBy', ownerScope: 'ALL', ownerScopeReads: true } } });
    expect(scoped.status, said(scoped)).toBe(200);
    await expect.poll(async () => (await call(request, member!, 'GET', `/api/${accounts.name}/${theirs}`)).status, { timeout: 15_000 }).toBe(404);
  }

  test('diagnostics at save and in a check', async ({ request }) => {
    // R43, R44, R53
    for (const [expression, code] of [
      ['account.missing', 'UNKNOWN_FIELD'],
      ['name.region', 'RELATED_REFERENCE'],
    ] as const) {
      const reply = await postField(request, tenantA, deals.id, { name: uniqueName('bad').replace(/_/g, ''), type: 'FORMULA', formula: text(expression) });
      expect(reply.status, said(reply)).toBe(400);
      const [error] = errorsOf(reply);
      expect(error, said(reply)).toMatchObject({ code: 'FORMULA_INVALID', source: { pointer: '/data/attributes/formula' } });
      const drafted = await check(request, expression);
      expect(drafted.status, said(drafted)).toBe(201);
      expect(resourceOf(drafted).attributes.valid, said(drafted)).toBe(false);
      expect(said(reply)).toContain(code);
      expect(said(drafted)).toContain(code);
    }
    // The same draft is good where a path is read, and refused by name where it is not.
    const good = resourceOf(await check(request, 'account.region', { usedBy: 'formula-field', values: { 'account.region': 'North' } }));
    expect(good.attributes).toMatchObject({ valid: true });
    expect(JSON.stringify(good.attributes)).toContain('North');
    const refused = await check(request, "account.region = 'North'", { returnType: 'BOOLEAN', usedBy: 'approval-condition' });
    expect(resourceOf(refused).attributes.valid, said(refused)).toBe(false);
    expect(said(refused)).toContain('RELATED_UNAVAILABLE');
  });

  test('a new collection saves a formula over its own new reference', async ({ request }) => {
    // R43: the author reads what the same request creates; the fixture adds its fields one by one.
    const name = uniqueName('acc_p840_n');
    const made = await withCollectionPrefix(name, (idPrefix) => call(request, tenantA, 'POST', '/api/collection-definitions', {
      data: { type: 'collection-definitions', attributes: { name, idPrefix, displayName: name, fields: [
        { name: 'region', type: 'FORMULA', formula: text('account.region') },
        { name: 'account', type: 'LOOKUP', reference: { collection: accounts.name } },
      ] } } }));
    expect(made.status, said(made)).toBe(201);
    const [collection] = resourcesOf(await call(request, tenantA, 'GET', `/api/collections?filter[name][eq]=${name}`));
    await deleteCollection(request, tenantA, String(collection?.id));
  });

  test('a hidden target field removes the formula, its expression and its error', async ({ request }) => {
    // R46
    const profile = await grantMember(request);
    const id = await deal(request, await account(request, 'North'));
    expect((await read(request, id, member!)).attributes.region).toBe('North');
    const hidden = await call(request, tenantA, 'POST', '/api/profile-field-permissions', { data: { type: 'profile-field-permissions',
      attributes: { visibility: 'HIDDEN' }, relationships: { profileId: { data: { type: 'profiles', id: profile } },
        fieldId: { data: { type: 'fields', id: accounts.fieldIds.region } } } } });
    expect(hidden.status, said(hidden)).toBe(201);
    await expect.poll(async () => 'region' in (await read(request, id, member!)).attributes, { timeout: 15_000 }).toBe(false);
    const row = await read(request, id, member!);
    expect(row.attributes).not.toHaveProperty('unused');
    expect(row.meta?.formulaErrors).toBeUndefined();
    const definition = definitionOf(await call(request, member!, 'GET', `/api/collection-definitions/${deals.name}`));
    expect(JSON.stringify(definition)).not.toContain('account.region');
    expect((await call(request, member!, 'GET', `/api/${deals.name}?fields[${deals.name}]=region`)).status).toBeGreaterThanOrEqual(400);
    // The administrator's view of the same record does not change.
    expect((await read(request, id)).attributes.region).toBe('North');
  });

  test('an unreadable target answers one error, an unused branch included; an empty reference and a deleted target are null', async ({ request }) => {
    // R47
    await grantMember(request);
    const theirs = await account(request, 'Secret North');
    const mine = await account(request, 'South', member!);
    const [closed, open, none] = [await deal(request, theirs), await deal(request, mine), await deal(request, null)];
    await ownRowsOnly(request, theirs);
    const row = await read(request, closed, member!);
    expect(row.attributes).toMatchObject({ region: null, unused: null });
    expect(row.meta?.formulaErrors).toMatchObject({ region: { code: 'RELATED_NOT_READABLE' }, unused: { code: 'RELATED_NOT_READABLE' } });
    expect(JSON.stringify(row)).not.toContain('Secret');
    expect((await read(request, open, member!)).attributes).toMatchObject({ region: 'South', unused: 'x' });
    const empty = await read(request, none, member!);
    expect(empty.attributes).toMatchObject({ region: null, unused: 'x' });
    expect(empty.meta?.formulaErrors).toBeUndefined();
    // Deleting a LOOKUP's target clears the reference, so it reads as an empty one.
    const removed = await call(request, tenantA, 'DELETE', `/api/${accounts.name}/${theirs}`);
    expect([200, 204], said(removed)).toContain(removed.status);
    const cleared = await read(request, closed, member!);
    expect(cleared.attributes).toMatchObject({ region: null, unused: 'x' });
    expect(cleared.meta?.formulaErrors).toBeUndefined();
  });

  test('a rule judges the new reference', async ({ request }) => {
    // R48
    await rule(request, "account.region = 'South'");
    const [north, south] = [await account(request, 'North'), await account(request, 'South')];
    let reply: ApiResult | undefined;
    await expect.poll(async () => (reply = await postRecord(request, tenantA, deals.name, { name: uniqueName('d') }, about(south))).status).toBe(422);
    expect(errorsOf(reply!)[0]?.code).toBe('VALIDATION_RULE_FAILED');
    const id = await deal(request, north);
    const moved = await patchRecord(request, tenantA, deals.name, id, {}, { relationships: about(south) });
    expect(moved.status, said(moved)).toBe(422);
    expect((await patchRecord(request, tenantA, deals.name, id, { name: 'renamed' })).status).toBe(200);
  });

  test('a rule over a record the writer cannot open refuses the write', async ({ request }) => {
    // R48
    await grantMember(request);
    await rule(request, "account.region = 'South'");
    const [theirs, mine] = [await account(request, 'North'), await account(request, 'North', member!)];
    await ownRowsOnly(request, theirs);
    const post = (id: string) => postRecord(request, member!, deals.name, { name: uniqueName('d') }, about(id));
    await expect.poll(async () => (await post(mine)).status, { timeout: 15_000 }).toBe(201);
    const refused = await post(theirs);
    expect(refused.status, said(refused)).toBe(403);
    expect(errorsOf(refused)[0]?.meta).toMatchObject({ reason: 'ruleSourceHidden' });
    expect(said(refused)).not.toContain('Not in the south');
  });

  test('a rule over a hidden field closes the write', async ({ request }) => {
    // R46, R48
    const profile = await grantMember(request);
    await rule(request, "account.region = 'South'");
    const north = await account(request, 'North');
    const post = () => postRecord(request, member!, deals.name, { name: uniqueName('d') }, about(north));
    await expect.poll(async () => (await post()).status, { timeout: 15_000 }).toBe(201);
    const hidden = await call(request, tenantA, 'POST', '/api/profile-field-permissions', { data: { type: 'profile-field-permissions',
      attributes: { visibility: 'HIDDEN' }, relationships: { profileId: { data: { type: 'profiles', id: profile } },
        fieldId: { data: { type: 'fields', id: accounts.fieldIds.region } } } } });
    expect(hidden.status, said(hidden)).toBe(201);
    await expect.poll(async () => (await post()).status, { timeout: 15_000 }).toBe(403);
  });

  test('a related change shows on the next read and changes nothing stored', async ({ request }) => {
    // R49, R50: no write, no version and no `updatedAt` on the deal.
    const north = await account(request, 'North');
    const id = await deal(request, north);
    const before = (await read(request, id)).attributes;
    const versions = async () => (await call(request, tenantA, 'GET', `/api/${deals.name}/${id}/_history`)).body.data;
    const history = await versions();
    expect((await patchRecord(request, tenantA, accounts.name, north, { region: 'East' })).status).toBe(200);
    const after = (await read(request, id)).attributes;
    expect(before.region).toBe('North');
    expect(after.region).toBe('East');
    expect(after.updatedAt).toBe(before.updatedAt);
    expect(await versions()).toEqual(history);
  });

  test('the target field cannot be deleted while a formula reads it', async ({ request }) => {
    // R51
    for (const id of [accounts.fieldIds.region, deals.fieldIds.account]) {
      const reply = await call(request, tenantA, 'DELETE', `/api/fields/${id}`);
      expect(reply.status, said(reply)).toBe(409);
      expect(errorsOf(reply)[0]?.code).toBe('IN_USE');
    }
    for (const name of ['region', 'unused']) {
      expect((await call(request, tenantA, 'DELETE', `/api/fields/${deals.fieldIds[name]}`)).status).toBe(204);
    }
    expect((await call(request, tenantA, 'DELETE', `/api/fields/${accounts.fieldIds.region}`)).status).toBe(204);
  });

  test('one plan changes both collections', async ({ request }) => {
    // R51: the plan judges a path against its own end state.
    const formula = (path: string) => ({ configType: 'fields', content: { collectionId: deals.name, name: 'city', fieldType: 'FORMULA', formula: text(path) } });
    const city = { configType: 'fields', content: { collectionId: accounts.name, name: 'city', fieldType: 'STRING' } };
    const plan = (items: readonly Json[]) => call(request, tenantA, 'POST', '/api/admin/config/plans',
      { data: { type: 'config-plans', attributes: { items, deletes: [] } } });
    let reply: ApiResult | undefined;
    await expect.poll(async () => (reply = await plan([formula('account.city')])).status, { timeout: 30_000 }).toBe(422);
    expect(said(reply!)).toContain('FORMULA_INVALID');
    await expect.poll(async () => (reply = await plan([formula('account.city'), city])).status, { timeout: 30_000 }).toBe(200);
    expect(said(reply!)).toContain(`${accounts.name}.city`);
    expect(said(reply!)).toContain(`${deals.name}.city`);
  });
});
