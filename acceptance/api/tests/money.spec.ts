/**
 * P10.03 — MONEY: an amount in a currency, exact (spec p10/03 R1, R3–R8). Written, not run
 * locally (no stack): CI's acceptance job runs it. The cases for R2 (the `money` attribute),
 * R9–R30, R36 and R38 wait for the rest of the slice (spec status line).
 *
 * Kelta Next suite. Environment: see ../support/collections.ts.
 */
import { expect, test } from '@playwright/test';
import {
  call,
  createUserCollection,
  deleteCollection,
  errorAtPointer,
  errorsOf,
  postField,
  postRecord,
  relationTo,
  resourceOf,
  show,
  targetOf,
  tenantA,
  type UserCollection,
} from '../support/collections';
import { forSlice } from '../support/slices';

test.describe('P10.03 money', forSlice('p10/03'), () => {
  const made: UserCollection[] = [];

  test.afterEach(async ({ request }) => {
    for (const collection of made.reverse()) {
      await deleteCollection(request, tenantA, collection);
    }
    made.length = 0;
  });

  async function priced(request: Parameters<typeof createUserCollection>[0]): Promise<UserCollection> {
    const created = await createUserCollection(request, tenantA, [{ name: 'price', type: 'MONEY' }], {}, {
      recordAccess: { canRead: true, canCreate: true },
    });
    made.push(created);
    return created;
  }

  test('MONEY is in the catalog, CURRENCY is not', async ({ request }) => {
    const money = await call(request, tenantA, 'GET', '/api/field-types?filter[key][eq]=MONEY');
    expect(money.status, show(money)).toBe(200);
    expect((money.body.data as unknown[]).length).toBe(1);
    const currency = await call(request, tenantA, 'GET', '/api/field-types?filter[key][eq]=CURRENCY');
    expect((currency.body.data as unknown[]).length, show(currency)).toBe(0);
  });

  test('the wire value is a string amount and a code; numbers and partial objects are refused', async ({ request }) => {
    const c = await priced(request);
    const ok = await postRecord(request, tenantA, c.name, { price: { amount: '12.5', currency: 'USD' } });
    expect(ok.status, show(ok)).toBe(201);
    const served = (ok.body.data as { attributes: Record<string, unknown> }).attributes.price;
    expect(served, 'served with exactly the exponent digits').toEqual({ amount: '12.50', currency: 'USD' });
    for (const bad of [{ amount: 12.5, currency: 'USD' }, { amount: '1e3', currency: 'USD' }, { currency: 'USD' }, { amount: '1', extra: 1 }]) {
      const result = await postRecord(request, tenantA, c.name, { price: bad });
      expect(result.status, show(result)).toBe(400);
    }
    const noCurrency = await postRecord(request, tenantA, c.name, { price: { amount: '1.00' } });
    errorAtPointer(noCurrency, '/data/attributes/price/currency', 'moneyCurrency');
  });

  test('JPY refuses 0.5, USD refuses 1.234, KWD takes 1.234, trailing zeros are exact, bigint overflow is moneyRange', async ({ request }) => {
    const c = await priced(request);
    errorAtPointer(await postRecord(request, tenantA, c.name, { price: { amount: '0.5', currency: 'JPY' } }), '/data/attributes/price/amount', 'moneyScale');
    errorAtPointer(await postRecord(request, tenantA, c.name, { price: { amount: '1.234', currency: 'USD' } }), '/data/attributes/price/amount', 'moneyScale');
    const kwd = await postRecord(request, tenantA, c.name, { price: { amount: '1.234', currency: 'KWD' } });
    expect(kwd.status, show(kwd)).toBe(201);
    const exact = await postRecord(request, tenantA, c.name, { price: { amount: '12.500', currency: 'USD' } });
    expect(exact.status, show(exact)).toBe(201);
    expect((exact.body.data as { attributes: { price: unknown } }).attributes.price).toEqual({ amount: '12.50', currency: 'USD' });
    errorAtPointer(await postRecord(request, tenantA, c.name, { price: { amount: '92233720368547758.08', currency: 'USD' } }), '/data/attributes/price/amount', 'moneyRange');
  });

  test('an unknown currency is refused and null clears both columns', async ({ request }) => {
    const c = await priced(request);
    errorAtPointer(await postRecord(request, tenantA, c.name, { price: { amount: '1', currency: 'ZZZ' } }), '/data/attributes/price/currency', 'moneyCurrency');
    const created = await postRecord(request, tenantA, c.name, { price: { amount: '3', currency: 'EUR' } });
    const id = (created.body.data as { id: string }).id;
    const cleared = await call(request, tenantA, 'PATCH', `/api/${c.name}/${id}`, { data: { type: c.name, id, attributes: { price: null } } });
    expect(cleared.status, show(cleared)).toBe(200);
    expect((cleared.body.data as { attributes: { price: unknown } }).attributes.price).toBeNull();
  });
  test('_aggregate: a sum is a money object per currency group, an open one is moneyCurrencyOpen, a bare groupBy is refused', async ({ request }) => {
    const c = await priced(request);
    for (const [amount, currency] of [['10.00', 'USD'], ['20.50', 'USD'], ['300', 'JPY']]) {
      const made = await postRecord(request, tenantA, c.name, { price: { amount, currency } });
      expect(made.status, show(made)).toBe(201);
    }
    const grouped = await call(request, tenantA, 'GET', `/api/${c.name}/_aggregate?groupBy=price.currency&sumOf=price.amount`);
    expect(grouped.status, show(grouped)).toBe(200);
    const groups = (grouped.body.data as { attributes: { groups: { key: Record<string, string>; sum: Record<string, unknown> }[] } }).attributes.groups;
    const by = Object.fromEntries(groups.map((g) => [g.key['price.currency'], g.sum['price.amount']]));
    expect(by.USD, 'exact, with the exponent digits').toEqual({ amount: '30.50', currency: 'USD' });
    expect(by.JPY).toEqual({ amount: '300', currency: 'JPY' });
    const open = await call(request, tenantA, 'GET', `/api/${c.name}/_aggregate?sumOf=price.amount`);
    expect(open.status, show(open)).toBe(400);
    for (const bare of ['groupBy=price&sumOf=price.amount', 'groupBy=price.amount']) {
      const refused = await call(request, tenantA, 'GET', `/api/${c.name}/_aggregate?${bare}`);
      expect(refused.status, show(refused)).toBe(400);
    }
  });
  test('a fixed-currency rollup is exact and rejects an overflowing child write', async ({ request }) => {
    const recordAccess = { canRead: true, canCreate: true };
    const parent = await createUserCollection(request, tenantA, [], {}, { recordAccess });
    made.push(parent);
    const money = { currency: { mode: 'fixed', code: 'USD' } };
    const child = await createUserCollection(request, tenantA, [
      { name: 'amount', type: 'MONEY', money },
      { name: 'mixed', type: 'MONEY', money: { currency: { mode: 'variable' } } },
      { name: 'owner', type: 'MASTER_DETAIL', relationships: targetOf(parent.id) },
    ], {}, { recordAccess });
    made.push(child);
    const rollup = { childCollection: child.name, relationshipField: 'owner', function: 'SUM' };
    const addTotal = (field: string) => postField(request, tenantA, parent.id, {
      name: 'total', type: 'ROLLUP_SUMMARY_MONEY', money, rollup: { ...rollup, field },
    });
    const refused = await addTotal('mixed');
    expect(refused.status, show(refused)).toBe(400);
    expect(errorsOf(refused)[0]).toMatchObject({ code: 'ROLLUP_INVALID', meta: { reason: 'moneyVariable' } });
    const added = await addTotal('amount');
    expect(added.status, show(added)).toBe(201);
    try {
      const order = await postRecord(request, tenantA, parent.name, {});
      expect(order.status, show(order)).toBe(201);
      const id = resourceOf(order).id;
      const readTotal = async () => {
        const result = await call(request, tenantA, 'GET', `/api/${parent.name}/${id}`);
        expect(result.status, show(result)).toBe(200);
        return resourceOf(result).attributes.total;
      };
      expect(await readTotal()).toBeNull();
      const addLine = (amount: string) => postRecord(request, tenantA, child.name, {
        amount: { amount, currency: 'USD' },
      }, { owner: relationTo(parent.name, id) });
      for (const amount of ['12.50', '0.25']) {
        const result = await addLine(amount);
        expect(result.status, show(result)).toBe(201);
      }
      expect(await readTotal()).toEqual({ amount: '12.75', currency: 'USD' });
      const overflow = await addLine('92233720368547758.07');
      expect(overflow.status, show(overflow)).toBe(422);
      expect(errorsOf(overflow)[0]?.code).toBe('ROLLUP_OVERFLOW');
      expect(await readTotal()).toEqual({ amount: '12.75', currency: 'USD' });
      const lines = await call(request, tenantA, 'GET', `/api/${child.name}`);
      expect(lines.status, show(lines)).toBe(200);
      expect(lines.body.data).toHaveLength(2);
    } finally {
      await call(request, tenantA, 'DELETE', `/api/fields/${resourceOf(added).id}?confirmDestructive=true`);
    }
  });

  test('encrypted money reads back with its currency and refuses amount filters', async ({ request }) => {
    const c = await createUserCollection(request, tenantA, [
      { name: 'sealedPrice', type: 'MONEY', encrypted: true },
      { name: 'plainPrice', type: 'MONEY' },
    ], {}, { recordAccess: { canRead: true, canCreate: true } });
    made.push(c);
    const money = { amount: '19.99', currency: 'USD' };
    const created = await postRecord(request, tenantA, c.name, { sealedPrice: money, plainPrice: money });
    expect(created.status, show(created)).toBe(201);
    const id = resourceOf(created).id;
    const read = await call(request, tenantA, 'GET', `/api/${c.name}/${id}`);
    expect(read.status, show(read)).toBe(200);
    expect(resourceOf(read).attributes).toMatchObject({ sealedPrice: money, plainPrice: money });
    const refused = await call(request, tenantA, 'GET', `/api/${c.name}?filter[sealedPrice.amount][gt]=1&filter[sealedPrice.currency][eq]=USD`);
    expect(refused.status, show(refused)).toBe(400);
  });

});
