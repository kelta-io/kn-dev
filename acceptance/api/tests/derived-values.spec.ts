/**
 * P8.16 derived values (specs/p8/16-reactive-record-forms.md). Runs on Kelta Next only; every case
 * waits for the slice (`forSlice('p8/16')`).
 *
 * Fixture (per case): `<products>` with `name` STRING and `listPrice` DOUBLE; `<lines>` with `name`
 * STRING, `product` LOOKUP to `<products>`, `quantity` INTEGER, `discount` DOUBLE, `unitPrice`
 * DOUBLE derived from the product's `listPrice` (editable) and `net` DOUBLE derived as
 * `unitPrice * quantity`. The security cases grant the member's profile their own access.
 */
import { expect, test } from '@playwright/test';
import { createUserCollection, definitionOf, deleteCollection, postField, relationTo, targetOf, tenantA, uniqueName, type UserCollection } from '../support/collections';
import { readAttributes } from '../support/field-types';
import { createRecord, patchRecord, postRecord } from '../support/records';
import { call, errorsOf, identityOf, member, resourceOf, resourcesOf, type ApiResult } from '../support/tenancy';
import { forSlice } from '../support/slices';

type Request = Parameters<typeof createUserCollection>[0];
const ACCESS = { recordAccess: { canRead: true, canCreate: true, canEdit: true, canDelete: true } };
const UNIT_PRICE = { expression: 'price', lookups: { price: { reference: 'product', field: 'listPrice' } }, editable: true };
const NET = { expression: 'unitPrice * quantity' };

function refused(reply: ApiResult, status: number, code: string, pointer: string) {
  expect(reply.status, JSON.stringify(reply.body)).toBe(status);
  expect(errorsOf(reply)).toEqual(expect.arrayContaining([expect.objectContaining({
    code, source: expect.objectContaining({ pointer }),
  })]));
}

function patchField(request: Request, collection: UserCollection, name: string, attributes: Record<string, unknown>): Promise<ApiResult> {
  const id = collection.fieldIds[name];
  return call(request, tenantA, 'PATCH', `/api/fields/${id}`, { data: { type: 'fields', id, attributes } });
}

test.describe('P8.16 derived values', forSlice('p8/16'), () => {
  let products: UserCollection;
  let lines: UserCollection;
  let pen: string;
  let ink: string;

  /** A line of `product` (by id) with the given attributes. */
  const postLine = (request: Request, product: string | null, attributes: Record<string, unknown>) =>
    postRecord(request, tenantA, lines.name, { name: uniqueName('line'), ...attributes },
      product === null ? undefined : { product: relationTo(products.name, product) });
  const createLine = (request: Request, product: string | null, attributes: Record<string, unknown>) =>
    createRecord(request, tenantA, lines.name, { name: uniqueName('line'), ...attributes },
      product === null ? undefined : { product: relationTo(products.name, product) });
  const read = (request: Request, id: string) => readAttributes(request, tenantA, lines.name, id);

  test.beforeEach(async ({ request }) => {
    products = await createUserCollection(request, tenantA, [
      { name: 'name', type: 'STRING' },
      { name: 'listPrice', type: 'DOUBLE' },
    ], { name: uniqueName('acc_p816_p') }, ACCESS);
    lines = await createUserCollection(request, tenantA, [
      { name: 'name', type: 'STRING' },
      { name: 'product', type: 'LOOKUP', relationships: targetOf(products.id) },
      { name: 'quantity', type: 'INTEGER' },
      { name: 'discount', type: 'DOUBLE' },
      { name: 'unitPrice', type: 'DOUBLE', derive: UNIT_PRICE },
      { name: 'net', type: 'DOUBLE', derive: NET },
    ], { name: uniqueName('acc_p816_l') }, ACCESS);
    pen = (await createRecord(request, tenantA, products.name, { name: 'Pen', listPrice: 2.5 })).id;
    ink = (await createRecord(request, tenantA, products.name, { name: 'Ink', listPrice: 4 })).id;
  });
  test.afterEach(async ({ request }) => {
    // A lookup's target field is held by the derivation (409 IN_USE): the lines go first.
    if (lines) await deleteCollection(request, tenantA, lines);
    if (products) await deleteCollection(request, tenantA, products);
  });

  test('a create derives every derived field', async ({ request }) => {
    // R8
    const line = await createLine(request, pen, { quantity: 4 });
    expect(await read(request, line.id)).toMatchObject({ unitPrice: 2.5, net: 10 });
    // The create's own answer carries the values too.
    const created = await postLine(request, ink, { quantity: 2 });
    expect(resourceOf(created).attributes).toMatchObject({ unitPrice: 4, net: 8 });
  });

  test('a lookup copies the referenced record\'s field', async ({ request }) => {
    // R9, C3: a snapshot; a later price change does not rewrite the line.
    const line = await createLine(request, pen, { quantity: 1 });
    expect((await patchRecord(request, tenantA, products.name, pen, { listPrice: 9 })).status).toBe(200);
    expect(await read(request, line.id)).toMatchObject({ unitPrice: 2.5, net: 2.5 });
    // A blank reference makes the lookup null.
    const none = await createLine(request, null, { quantity: 3 });
    expect(await read(request, none.id)).toMatchObject({ unitPrice: null, net: null });
  });

  test('a chain derives in dependency order', async ({ request }) => {
    // R4, R9: `net` reads `unitPrice`, derived in the same write.
    const line = await createLine(request, ink, { quantity: 3 });
    expect(await read(request, line.id)).toMatchObject({ unitPrice: 4, net: 12 });
    const moved = await patchRecord(request, tenantA, lines.name, line.id, {}, { relationships: { product: relationTo(products.name, pen) } });
    expect(moved.status, JSON.stringify(moved.body)).toBe(200);
    expect(await read(request, line.id)).toMatchObject({ unitPrice: 2.5, net: 7.5 });
  });

  test('an update derives only when a source is supplied', async ({ request }) => {
    // R8, C5
    const line = await createLine(request, pen, { quantity: 2 });
    expect((await patchRecord(request, tenantA, products.name, pen, { listPrice: 3 })).status).toBe(200);
    // No source: nothing derives.
    expect((await patchRecord(request, tenantA, lines.name, line.id, { discount: 1 })).status).toBe(200);
    expect(await read(request, line.id)).toMatchObject({ unitPrice: 2.5, net: 5 });
    // `quantity` is a source of `net` only.
    expect((await patchRecord(request, tenantA, lines.name, line.id, { quantity: 4 })).status).toBe(200);
    expect(await read(request, line.id)).toMatchObject({ unitPrice: 2.5, net: 10 });
    // Supplying the reference again, even unchanged, derives the lookup and the chain.
    const again = await patchRecord(request, tenantA, lines.name, line.id, {}, { relationships: { product: relationTo(products.name, pen) } });
    expect(again.status, JSON.stringify(again.body)).toBe(200);
    expect(await read(request, line.id)).toMatchObject({ unitPrice: 3, net: 12 });
  });

  test('a record from before the derivation takes unrelated edits', async ({ request }) => {
    // R8, Q2: no backfill, and an unrelated edit leaves it alone.
    const line = await createLine(request, pen, { quantity: 2 });
    const added = await postField(request, tenantA, lines.id, { name: 'doubled', type: 'DOUBLE', derive: { expression: 'quantity * 2' } });
    expect(added.status, JSON.stringify(added.body)).toBe(201);
    await expect.poll(async () => (await patchRecord(request, tenantA, lines.name, line.id, { discount: 1 })).status).toBe(200);
    expect((await read(request, line.id)).doubled ?? null).toBeNull();
    expect((await patchRecord(request, tenantA, lines.name, line.id, { quantity: 5 })).status).toBe(200);
    expect(await read(request, line.id)).toMatchObject({ doubled: 10 });
  });

  test('a non-editable derived field refuses a value', async ({ request }) => {
    // R10: refused even when equal to the derived value.
    refused(await postLine(request, pen, { quantity: 2, net: 5 }), 400, 'computed', '/data/attributes/net');
    const line = await createLine(request, pen, { quantity: 2 });
    refused(await patchRecord(request, tenantA, lines.name, line.id, { net: 5 }), 400, 'computed', '/data/attributes/net');
  });

  test('an editable derived field keeps the caller\'s value until a source is supplied again', async ({ request }) => {
    // R10
    const line = await createLine(request, pen, { quantity: 2, unitPrice: 2 });
    expect(await read(request, line.id)).toMatchObject({ unitPrice: 2, net: 4 });
    expect((await patchRecord(request, tenantA, lines.name, line.id, { unitPrice: 1.5 })).status).toBe(200);
    expect(await read(request, line.id)).toMatchObject({ unitPrice: 1.5, net: 3 });
    const again = await patchRecord(request, tenantA, lines.name, line.id, {}, { relationships: { product: relationTo(products.name, ink) } });
    expect(again.status, JSON.stringify(again.body)).toBe(200);
    expect(await read(request, line.id)).toMatchObject({ unitPrice: 4, net: 8 });
  });

  test('an immutable derived field is a create-time snapshot', async ({ request }) => {
    // R11
    const added = await postField(request, tenantA, lines.id, { name: 'firstQuantity', type: 'INTEGER', immutable: true, derive: { expression: 'quantity' } });
    expect(added.status, JSON.stringify(added.body)).toBe(201);
    let line: { id: string } | undefined;
    await expect.poll(async () => {
      const reply = await postLine(request, pen, { quantity: 2 });
      if (reply.status === 201) line = resourceOf(reply);
      return reply.status;
    }).toBe(201);
    expect(await read(request, line!.id)).toMatchObject({ firstQuantity: 2 });
    expect((await patchRecord(request, tenantA, lines.name, line!.id, { quantity: 7 })).status).toBe(200);
    expect(await read(request, line!.id)).toMatchObject({ firstQuantity: 2, net: 17.5 });
  });

  test('a run-time failure refuses the write', async ({ request }) => {
    // R13
    expect((await postField(request, tenantA, lines.id, { name: 'share', type: 'DOUBLE', derive: { expression: 'quantity / discount' } })).status).toBe(201);
    let reply: ApiResult | undefined;
    await expect.poll(async () => (reply = await postLine(request, pen, { quantity: 2, discount: 0 })).status).toBe(422);
    const [error] = errorsOf(reply!);
    expect(error).toMatchObject({ code: 'DERIVED_VALUE_ERROR', source: { pointer: '/data/attributes/share' }, meta: { field: 'share' } });
    expect(typeof (error?.meta as Record<string, unknown>)?.diagnostic).toBe('string');
    expect((await call(request, tenantA, 'GET', `/api/${lines.name}?filter[discount][eq]=0`)).body.data).toEqual([]);
  });

  test('a derived value that breaks a validation rule is answered at its field', async ({ request }) => {
    // R13: a field check, then a rule, as if the caller had sent the value.
    expect((await patchField(request, lines, 'net', { constraints: { maxValue: 100 } })).status).toBe(200);
    let reply: ApiResult = await postLine(request, ink, { quantity: 50 });
    await expect.poll(async () => (reply = await postLine(request, ink, { quantity: 50 })).status).toBe(400);
    refused(reply, 400, 'maxValue', '/data/attributes/net');
    const rule = await call(request, tenantA, 'POST', '/api/validation-rules', { data: { type: 'validation-rules',
      attributes: { name: uniqueName('cheap'), errorConditionFormula: 'net < 5', errorMessage: 'Too small an order', errorField: 'net' },
      relationships: { collectionId: { data: { type: 'collections', id: lines.id } } } } });
    expect(rule.status, JSON.stringify(rule.body)).toBe(201);
    await expect.poll(async () => (reply = await postLine(request, pen, { quantity: 1 })).status).toBe(422);
    expect(errorsOf(reply)[0]?.source?.pointer).toBe('/data/attributes/net');
    expect((await postLine(request, pen, { quantity: 2 })).status).toBe(201);
  });

  test('a derivation that does not check is refused on save', async ({ request }) => {
    // R1
    for (const [expression, diagnostic] of [['quantity *', 'SYNTAX'], ['missing * 2', 'UNKNOWN_FIELD'], ['quantity > 1', 'RETURN_TYPE']] as const) {
      const reply = await postField(request, tenantA, lines.id, { name: uniqueName('bad').replace(/_/g, ''), type: 'DOUBLE', derive: { expression } });
      refused(reply, 400, 'FORMULA_INVALID', '/data/attributes/derive');
      expect(JSON.stringify(errorsOf(reply)[0]?.meta), expression).toContain(diagnostic);
    }
    // A draft is checked with its lookups.
    const check = await call(request, tenantA, 'POST', '/api/formula-checks', {
      data: { type: 'formula-checks', attributes: { expression: 'price * quantity', returnType: 'NUMBER',
        lookups: { price: { reference: 'product', field: 'listPrice' } } },
      relationships: { collectionId: { data: { type: 'collections', id: lines.id } } } },
    });
    expect(check.status, JSON.stringify(check.body)).toBe(201);
    expect(resourceOf(check).attributes).toMatchObject({ valid: true });
  });

  test('a lookup needs a single-valued, non-polymorphic reference', async ({ request }) => {
    // R2
    const notReference = await postField(request, tenantA, lines.id, { name: 'bad1', type: 'DOUBLE',
      derive: { expression: 'p', lookups: { p: { reference: 'quantity', field: 'listPrice' } } } });
    refused(notReference, 400, 'VALIDATION_FAILED', '/data/attributes/derive/lookups/p');
    const noField = await postField(request, tenantA, lines.id, { name: 'bad2', type: 'DOUBLE',
      derive: { expression: 'p', lookups: { p: { reference: 'product', field: 'missing' } } } });
    refused(noField, 400, 'VALIDATION_FAILED', '/data/attributes/derive/lookups/p');
    const shadow = await postField(request, tenantA, lines.id, { name: 'bad3', type: 'DOUBLE',
      derive: { expression: 'quantity', lookups: { quantity: { reference: 'product', field: 'listPrice' } } } });
    refused(shadow, 400, 'VALIDATION_FAILED', '/data/attributes/derive/lookups/quantity');
  });

  test('a derivation may not read an encrypted field', async ({ request }) => {
    // R3
    const sealed = await postField(request, tenantA, lines.id, { name: 'taxCode', type: 'STRING', encrypted: true, classification: 'pii' });
    expect(sealed.status, JSON.stringify(sealed.body)).toBe(201);
    const reply = await postField(request, tenantA, lines.id, { name: 'code', type: 'STRING', derive: { expression: 'taxCode' } });
    refused(reply, 400, 'FORMULA_INVALID', '/data/attributes/derive');
    expect(JSON.stringify(errorsOf(reply)[0]?.meta)).toContain('PROTECTED_FIELD');
    const own = await patchField(request, lines, 'net', { derive: { expression: 'net + 1' } });
    refused(own, 400, 'FORMULA_INVALID', '/data/attributes/derive');
  });

  test('derivations may chain but not cycle', async ({ request }) => {
    // R4
    const reply = await patchField(request, lines, 'unitPrice', { derive: { expression: 'net / quantity', editable: true } });
    refused(reply, 400, 'VALIDATION_FAILED', '/data/attributes/derive');
    expect(errorsOf(reply)[0]?.detail).toMatch(/^Derived values form a cycle: /);
  });

  test('a field a derivation reads cannot be deleted', async ({ request }) => {
    // R6: an expression source, a lookup's reference and a lookup's target field.
    for (const id of [lines.fieldIds.quantity, lines.fieldIds.product, products.fieldIds.listPrice]) {
      const reply = await call(request, tenantA, 'DELETE', `/api/fields/${id}`);
      expect(reply.status, JSON.stringify(reply.body)).toBe(409);
      expect(errorsOf(reply)[0]?.code).toBe('IN_USE');
    }
    expect((await patchField(request, lines, 'net', { derive: null })).status).toBe(200);
    expect((await call(request, tenantA, 'DELETE', `/api/fields/${lines.fieldIds.quantity}`)).status).toBe(204);
  });

  test('a rollup sums a derived field', async ({ request }) => {
    // R17, C6
    const order = await createUserCollection(request, tenantA, [{ name: 'name', type: 'STRING' }], { name: uniqueName('acc_p816_o') }, ACCESS);
    try {
      const owner = await postField(request, tenantA, lines.id, { name: 'owner', type: 'MASTER_DETAIL', relationships: targetOf(order.id) });
      expect(owner.status, JSON.stringify(owner.body)).toBe(201);
      const total = await postField(request, tenantA, order.id, { name: 'total', type: 'ROLLUP_SUMMARY',
        rollup: { childCollection: lines.name, relationshipField: 'owner', function: 'SUM', field: 'net' } });
      expect(total.status, JSON.stringify(total.body)).toBe(201);
      const parent = await createRecord(request, tenantA, order.name, { name: 'o' });
      const ownedBy = { product: relationTo(products.name, pen), owner: relationTo(order.name, parent.id) };
      await expect.poll(async () => (await postRecord(request, tenantA, lines.name, { name: uniqueName('l'), quantity: 2 }, ownedBy)).status).toBe(201);
      expect((await postRecord(request, tenantA, lines.name, { name: uniqueName('l'), quantity: 4 }, ownedBy)).status).toBe(201);
      expect(await readAttributes(request, tenantA, order.name, parent.id)).toMatchObject({ total: 15 });
    } finally {
      const fields = await call(request, tenantA, 'GET', `/api/fields?filter[collectionId][eq]=${order.id}&page[size]=200`);
      for (const field of resourcesOf(fields).filter((f) => f.attributes.rollup)) await call(request, tenantA, 'DELETE', `/api/fields/${field.id}`);
      await deleteCollection(request, tenantA, lines);
      await deleteCollection(request, tenantA, order);
    }
  });

  test('a derived field filters, sorts and aggregates', async ({ request }) => {
    // R17
    await createLine(request, pen, { quantity: 1 });
    await createLine(request, ink, { quantity: 3 });
    await createLine(request, pen, { quantity: 4 });
    const listed = await call(request, tenantA, 'GET', `/api/${lines.name}?filter[net][gte]=10&sort=-net&fields[${lines.name}]=net`);
    expect(listed.status, JSON.stringify(listed.body)).toBe(200);
    expect(resourcesOf(listed).map((r) => r.attributes)).toEqual([{ net: 12 }, { net: 10 }]);
    const summed = await call(request, tenantA, 'GET', `/api/${lines.name}/_aggregate?sumOf=net`);
    expect(summed.status, JSON.stringify(summed.body)).toBe(200);
    expect(JSON.stringify(summed.body)).toContain('24.5');
  });

  test('the definition serves the derivation', async ({ request }) => {
    // R18
    const definition = definitionOf(await call(request, tenantA, 'GET', `/api/collection-definitions/${lines.name}`));
    const fields = definition.fields as Array<Record<string, unknown>>;
    expect(fields.find((f) => f.name === 'net')).toMatchObject({ derive: { expression: NET.expression }, readOnly: true });
    expect(fields.find((f) => f.name === 'net')?.required ?? false).toBe(false);
    const unitPrice = fields.find((f) => f.name === 'unitPrice');
    expect(unitPrice).toMatchObject({ derive: UNIT_PRICE });
    expect(unitPrice?.readOnly ?? false).toBe(false);
  });

  test.describe('a caller who cannot read a source', () => {
    let grants: string[] = [];
    test.beforeEach(async ({ request }) => {
      expect(member, 'selected milestone requires MEMBER_TOKEN').not.toBeNull();
      const profile = (await identityOf(request, member!)).profileId;
      expect(profile, 'the member has a profile').not.toBeNull();
      const hidden = await call(request, tenantA, 'POST', '/api/profile-field-permissions', {
        data: { type: 'profile-field-permissions', attributes: { visibility: 'HIDDEN' }, relationships: {
          profileId: { data: { type: 'profiles', id: profile } },
          fieldId: { data: { type: 'fields', id: products.fieldIds.listPrice } },
        } },
      });
      expect(hidden.status, JSON.stringify(hidden.body)).toBe(201);
      grants = [`/api/profile-field-permissions/${resourceOf(hidden).id}`];
      for (const collection of [products, lines]) {
        const access = await call(request, tenantA, 'POST', '/api/profile-object-permissions', {
          data: { type: 'profile-object-permissions', attributes: { canCreate: true, canRead: true, canEdit: true, canDelete: false },
            relationships: { profileId: { data: { type: 'profiles', id: profile } }, collectionId: { data: { type: 'collections', id: collection.id } } } },
        });
        expect(access.status, JSON.stringify(access.body)).toBe(201);
        grants.push(`/api/profile-object-permissions/${resourceOf(access).id}`);
      }
      await expect.poll(async () => (await call(request, member!, 'GET', `/api/${lines.name}`)).status, { timeout: 15_000 }).toBe(200);
    });
    test.afterEach(async ({ request }) => {
      for (const grant of grants.reverse()) await call(request, tenantA, 'DELETE', grant);
    });

    test('cannot derive from it', async ({ request }) => {
      // R14: a write that would derive from the hidden price is refused before anything derives.
      const write = await postRecord(request, member!, lines.name, { name: uniqueName('m'), quantity: 1 }, { product: relationTo(products.name, pen) });
      refused(write, 403, 'FORBIDDEN', '/data/attributes/unitPrice');
      expect(errorsOf(write)[0]?.meta).toMatchObject({ reason: 'derivedSourceHidden' });
      // A write that supplies no source of the hidden derivation is not affected.
      const line = await createLine(request, pen, { quantity: 1 });
      expect((await patchRecord(request, member!, lines.name, line.id, { discount: 2 })).status).toBe(200);
    });

    test('gets only editable', async ({ request }) => {
      // R18
      const definition = definitionOf(await call(request, member!, 'GET', `/api/collection-definitions/${lines.name}`));
      const fields = definition.fields as Array<Record<string, unknown>>;
      expect(fields.find((f) => f.name === 'unitPrice')?.derive).toEqual({ editable: true });
      // `net` reads `unitPrice`, which reads the hidden price: hidden transitively.
      expect(fields.find((f) => f.name === 'net')?.derive).toEqual({ editable: false });
    });
  });
});
