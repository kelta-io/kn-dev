/**
 * P8.15 — reference columns in `kn.data-table` (kn-dev spec specs/p8/15-line-grid.md R29–R31): a
 * query source's `include` brings each row's referenced record, and a `format: "reference"` column
 * shows its label, never its id. Kelta Next suite; skipped until the stack builds p8/15.
 *
 * Environment: see ../../support/ui.ts; the member cases need UI_MEMBER_USERNAME.
 */
import type { APIRequestContext, Browser } from '@playwright/test';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type FixtureCall } from '../../../support/owned-record-access';
import { forSlice } from '../../support/slices';
import {
  api,
  type Collection,
  type DataFactory,
  eventually,
  expect,
  MEMBER,
  memberToken,
  newCapturedContext,
  STORAGE,
  tenantPath,
  test,
  UI_BASE_URL,
  uniqueName,
  WAITS,
} from '../../support/ui';

interface Orders {
  readonly products: Collection;
  readonly orders: Collection;
  readonly productId: string;
  readonly productName: string;
  readonly view: { readonly id: string; readonly name: string };
}

/** A product, an order that references it, and a view of the orders with a reference column. */
async function ordersWithProducts(request: APIRequestContext, data: DataFactory): Promise<Orders> {
  const access = { recordAccess: { canRead: true, canCreate: true } };
  const products = await data.defineCollection(
    { displayField: 'name', fields: [{ name: 'name', displayName: 'Name', type: 'STRING', required: true }] },
    access,
  );
  const orders = await data.defineCollection(
    {
      displayField: 'title',
      fields: [
        { name: 'title', displayName: 'Title', type: 'STRING', required: true },
        { name: 'product', displayName: 'Product', type: 'LOOKUP', referenceTarget: products.name },
      ],
    },
    access,
  );
  const productName = uniqueName('Gadget');
  const product = await api(request, 'POST', `/api/${products.name}`, {
    data: { type: products.name, attributes: { name: productName } },
  });
  expect(product.status, product.text.slice(0, 300)).toBe(201);
  const productId = String((product.body.data as { id: unknown }).id);
  const order = await api(request, 'POST', `/api/${orders.name}`, {
    data: {
      type: orders.name,
      attributes: { title: 'Order 1' },
      relationships: { product: { data: { type: products.name, id: productId } } },
    },
  });
  expect(order.status, order.text.slice(0, 300)).toBe(201);
  const name = `acc.refs-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
  const view = await api(request, 'POST', '/api/ui-views', {
    data: {
      type: 'ui-views',
      attributes: {
        name,
        displayName: 'Orders',
        active: true,
        published: true,
        requiredPermission: null,
        definition: {
          schemaVersion: 1,
          state: {},
          actions: {},
          sources: {
            orders: {
              kind: 'query',
              collection: orders.name,
              select: ['title', 'product'],
              include: ['product'],
              pageSize: 10,
            },
          },
          nodes: [
            {
              kind: 'component',
              id: 'orders',
              type: 'kn.data-table',
              componentVersion: '1.3.0',
              props: {
                source: 'orders',
                label: 'Orders',
                columns: [
                  { label: 'Title', path: ['attributes', 'title'] },
                  { label: 'Product', path: ['relationships', 'product'], format: 'reference' },
                ],
              },
              slots: {},
              events: {},
            },
          ],
        },
      },
    },
  });
  expect(view.status, `orders view: ${view.text.slice(0, 300)}`).toBe(201);
  return { products, orders, productId, productName, view: { id: String((view.body.data as { id: unknown }).id), name } };
}

test.describe('P8.15 data table reference columns', forSlice('p8/15'), () => {
  let fixture: Orders | null = null;
  let granted: string | null = null;
  let member: Awaited<ReturnType<Browser['newContext']>> | null = null;
  test.afterEach(async ({ page }) => {
    await member?.close();
    if (granted !== null) {
      await releaseOwnedRecordAccess((method, path, body) => api(page.request, method, path, body), eventually, granted);
    }
    if (fixture !== null) {
      const removed = await api(page.request, 'DELETE', `/api/ui-views/${fixture.view.id}`);
      expect([204, 404], 'owned view cleanup').toContain(removed.status);
    }
    member = null;
    granted = null;
    fixture = null;
  });

  test("a reference column shows the product's name, not its id", async ({ page, request, data }) => {
    fixture = await ordersWithProducts(request, data);
    const reads = page.waitForRequest((r) => new URL(r.url()).pathname.endsWith(`/api/${fixture?.orders.name}`));
    await page.goto(tenantPath(`/app/views/${encodeURIComponent(fixture.view.name)}`));
    // One read of the orders brings the products (R29).
    expect(new URL((await reads).url()).searchParams.get('include')).toBe('product');
    const row = page.getByTestId('view-node-orders-table-row').first();
    await expect(row).toContainText(fixture.productName);
    await expect(row).not.toContainText(fixture.productId);
  });

  test('an unreadable target shows unavailable', async ({ page, browser, data }) => {
    test.skip(MEMBER === null, WAITS.member);
    const asMember = { Authorization: `Bearer ${memberToken()}` };
    const memberCall: FixtureCall = (method, path, body) => api(page.request, method, path, body, asMember);
    fixture = await ordersWithProducts(page.request, data);
    // The member may read the orders but holds no grant on the products.
    granted =
      (await grantOwnedRecordAccess(
        (method, path, body) => api(page.request, method, path, body),
        eventually,
        true,
        { id: fixture.orders.id, name: fixture.orders.name },
        { canRead: true },
        memberCall,
      )) ?? null;
    await eventually('the member reads the orders', async () => (await memberCall('GET', `/api/${fixture?.orders.name}`)).status === 200);
    expect((await memberCall('GET', `/api/${fixture.products.name}`)).status).toBe(403);

    member = await newCapturedContext(browser, { baseURL: UI_BASE_URL, storageState: STORAGE.member });
    const memberPage = await member.newPage();
    await memberPage.goto(tenantPath(`/app/views/${encodeURIComponent(fixture.view.name)}`));
    const row = memberPage.getByTestId('view-node-orders-table-row').first();
    await expect(row).toContainText('Order 1');
    await expect(row).toContainText('Record unavailable');
    await expect(row).not.toContainText(fixture.productId);
    await expect(row).not.toContainText(fixture.productName);
  });
});
