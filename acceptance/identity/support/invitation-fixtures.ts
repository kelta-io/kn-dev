/** Disposable tenant setting control shared by draft P2/17 cases. */
import { expect, type APIRequestContext } from '@playwright/test';
import { call, eventually, getSetting, isRecord, type ApiClient } from './identity';

const key = 'identity.auto-invite-on-create';
const values = '/api/admin/setting-values';
export interface AutoInviteObservation { readonly id: string; readonly etag: string }
export async function withAutoInvite(request: APIRequestContext, api: ApiClient, enabled: boolean, run: (setting: AutoInviteObservation) => Promise<void>) {
  const before = await call(request, api, 'GET', `${values}?filter%5Bkey%5D=${key}&filter%5Bscope%5D=tenant`);
  expect(before.status, 'read original tenant setting override').toBe(200);
  expect(Array.isArray(before.body.data), 'setting override list').toBe(true);
  const rows = Array.isArray(before.body.data) ? before.body.data.filter(isRecord).filter(row => isRecord(row.attributes) && row.attributes.key === key && row.attributes.scope === 'tenant') : [];
  expect(rows.length, 'at most one tenant override').toBeLessThanOrEqual(1);
  const original = rows[0];
  const oldValue = original && isRecord(original.attributes) ? original.attributes.value : undefined;
  let id = original ? String(original.id) : undefined;
  const write = async (value: unknown) => {
    const result = await call(request, api, id ? 'PATCH' : 'POST', id ? `${values}/${id}` : values, {
      data: { type: 'setting-values', ...(id ? { id } : {}),
        attributes: id ? { value } : { key, scope: 'tenant', value } },
    });
    expect([200, 201], 'write explicit tenant auto-invite setting').toContain(result.status);
    expect(isRecord(result.body.data), 'stored setting has resource id').toBe(true);
    id = String(isRecord(result.body.data) ? result.body.data.id : '');
    return id;
  };
  try {
    await write(enabled);
    await eventually('configured auto-invite is visible', async () => (await getSetting(request, api, key)) === enabled);
    const current = await call(request, api, 'GET', `/api/setting-values/${id}`);
    expect(current.status, 'read actual stored setting revision').toBe(200);
    const data = isRecord(current.body.data) ? current.body.data : {};
    const attrs = isRecord(data.attributes) ? data.attributes : {};
    expect(attrs.value, 'stored override matches the fixture').toBe(enabled);
    const etag = current.headers.etag;
    if (!id || !etag || etag.startsWith('W/')) throw new Error('auto-invite fixture requires a strong stored setting revision');
    await run({ id, etag });
  } finally {
    if (original) await write(oldValue);
    else if (id) expect((await call(request, api, 'DELETE', `${values}/${id}`)).status).toBe(204);
  }
}

