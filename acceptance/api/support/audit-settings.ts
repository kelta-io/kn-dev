/** Read the real effective audit fixture setting; never force producer progress. */
import { expect, type APIRequestContext } from '@playwright/test';
import { call, resourceOf, type Client } from './tenancy';
export async function adminRead(request: APIRequestContext, client: Client, key: string): Promise<{ value: unknown }> {
  const reply = await call(request, client, 'GET', `/api/admin/settings/${encodeURIComponent(key)}`);
  expect(reply.status).toBe(200);
  return { value: resourceOf(reply).attributes.value };
}
