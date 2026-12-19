/** Isolated-stack acceptance platform settings, restored after each case. */
import { expect, type APIRequestContext } from '@playwright/test';
import { call, create, resourceOf, resourcesOf, show, type Client } from './api';

const settingsPath = '/api/admin/setting-values';

export async function setPlatformSetting(request: APIRequestContext, client: Client, key: string, value: unknown) {
  const list = await call(request, client, 'GET', `${settingsPath}?filter[key]=${key}&filter[scope]=platform`);
  expect(list.status, show(list)).toBe(200);
  const [previous] = resourcesOf(list);
  if (!previous) {
    const made = await create(request, client, settingsPath, 'setting-values', { key, scope: 'platform', value });
    expect(made.status, show(made)).toBe(201);
    const row = resourceOf(made);
    return async () => {
      const removed = await call(request, client, 'DELETE', `${settingsPath}/${row.id}`);
      expect(removed.status, show(removed)).toBe(204);
    };
  }
  const patch = (next: unknown) => call(request, client, 'PATCH', `${settingsPath}/${previous.id}`, {
    data: { type: 'setting-values', id: previous.id, attributes: { value: next } },
  });
  const updated = await patch(value);
  expect(updated.status, show(updated)).toBe(200);
  return async () => {
    const restored = await patch(previous.attributes.value);
    expect(restored.status, show(restored)).toBe(200);
  };
}
