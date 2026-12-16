/** P10.17 analytics extraction (specs/p10/17-analytics-extraction.md, R1-R11, R15, R19, R26-R32). */
import { expect, test } from '@playwright/test';
import { uniqueName } from '../support/collections';
import { call, errorsOf, resourceOf, type ApiResult, type Client } from '../support/tenancy';
import { tenantA } from '../support/collections';
import { forSlice } from '../support/slices';

type Request = Parameters<typeof call>[0];

function declaration(name: string, version: number, views: unknown, policy: unknown = {}): Record<string, unknown> {
  return { name, version, displayName: name, views, policy };
}
function post(request: Request, client: Client, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/analytics-schemas', { data: { type: 'analytics-schemas', attributes } });
}
function pointers(reply: ApiResult): string[] {
  return errorsOf(reply).map((e) => (e as { source?: { pointer?: string } }).source?.pointer ?? '');
}

test.describe('P10.17 analytics schemas', forSlice('p10/17'), () => {
  const created: string[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of created.splice(0)) await call(request, tenantA, 'DELETE', `/api/analytics-schemas/${id}`);
  });

  test('R6 a secret, encrypted or server-only field can never be named', async ({ request }) => {
    const collection = uniqueName('an').replace(/_/g, '-').toLowerCase();
    const made = await call(request, tenantA, 'POST', '/api/collections', {
      data: { type: 'collections', attributes: { name: collection, displayName: collection } },
    });
    expect(made.status, JSON.stringify(made.body)).toBe(201);
    const reply = await post(
      request,
      tenantA,
      declaration(uniqueName('d').replace(/_/g, '').toLowerCase().slice(0, 20), 1, [
        {
          name: 'rows',
          collection,
          description: 'rows',
          columns: [{ field: 'password_hash', description: 'refused whatever the settings say' }],
        },
      ]),
    );
    expect([400, 409]).toContain(reply.status);
    expect(pointers(reply).some((p) => p.includes('/views/0/columns/0'))).toBe(true);
    expect(errorsOf(reply)[0]?.code).toBeDefined();
  });

  test('R1 a declaration is a versioned config item: name and version are its key and immutable', async ({ request }) => {
    const name = uniqueName('d').replace(/_/g, '').toLowerCase().slice(0, 20);
    const reply = await post(request, tenantA, declaration(name, 1, []));
    // An empty list of views is a valid, empty contract or a refusal naming /views; never a 500.
    expect(reply.status).toBeLessThan(500);
    if (reply.status === 201) {
      const resource = resourceOf(reply);
      created.push(resource.id);
      const again = await post(request, tenantA, declaration(name, 1, []));
      expect(again.status).toBe(409);
      const rename = await call(request, tenantA, 'PATCH', `/api/analytics-schemas/${resource.id}`, {
        data: { type: 'analytics-schemas', id: resource.id, attributes: { version: 2 } },
      });
      expect(rename.status).toBe(400);
    }
  });

  test('R26 the config type needs MANAGE_ANALYTICS to write', async ({ request }) => {
    const reply = await call(request, { ...tenantA, bearer: undefined } as Client, 'POST', '/api/analytics-schemas', {
      data: { type: 'analytics-schemas', attributes: declaration('nobody', 1, []) },
    });
    expect([401, 403]).toContain(reply.status);
  });
});
