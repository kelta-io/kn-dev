import { describe, expect, it } from 'vitest';
import { apiError, fakeApi, ownSettingValues } from '../testing/shell.tsx';
import { removeOwnSetting, writeOwnSetting } from './settings.ts';

describe('theme/settings › own values', () => {
  it('creates the value, then replaces it on the conflict (last write wins)', async () => {
    const own = ownSettingValues();
    const { client, requests } = fakeApi({}, own);
    await writeOwnSetting(client, 'ui.theme.mode', 'dark');
    expect(own.values.get('ui.theme.mode')?.value).toBe('dark');
    const id = own.values.get('ui.theme.mode')?.id;
    await writeOwnSetting(client, 'ui.theme.mode', 'light');
    expect(own.values.get('ui.theme.mode')).toEqual({ id, value: 'light' });
    expect(requests.map((r) => `${r.method} ${r.path}`)).toEqual([
      'POST /api/me/setting-values',
      'POST /api/me/setting-values',
      `PATCH /api/me/setting-values/${id}`,
    ]);
    expect(requests[0]?.body).toEqual({
      data: { type: 'setting-values', attributes: { key: 'ui.theme.mode', value: 'dark' } },
    });
    expect(requests[2]?.body).toEqual({ data: { type: 'setting-values', id, attributes: { value: 'light' } } });
  });

  it('any other failure is the caller’s', async () => {
    const { client } = fakeApi({ 'POST /api/me/setting-values': () => apiError(404, 'NOT_FOUND') });
    await expect(writeOwnSetting(client, 'ui.secret', 1)).rejects.toMatchObject({ status: 404 });
    const noId = fakeApi({ 'POST /api/me/setting-values': () => apiError(409, 'CONFLICT') });
    await expect(writeOwnSetting(noId.client, 'ui.density', 'normal')).rejects.toMatchObject({ status: 409 });
  });

  it('removes the value only when the predicate calls the stored one stale', async () => {
    const own = ownSettingValues({ 'ui.nav.menu': 'two' });
    const { client, requests } = fakeApi({}, own);
    const id = own.values.get('ui.nav.menu')?.id;
    await removeOwnSetting(client, 'ui.nav.menu', (value) => value === 'gone');
    expect(own.values.get('ui.nav.menu')?.value).toBe('two');
    await removeOwnSetting(client, 'ui.nav.menu', (value) => value === 'two');
    expect(own.values.has('ui.nav.menu')).toBe(false);
    expect(requests.map((r) => `${r.method} ${r.path}?${r.query}`)).toEqual([
      'GET /api/me/setting-values?filter%5Bkey%5D=ui.nav.menu',
      'GET /api/me/setting-values?filter%5Bkey%5D=ui.nav.menu',
      `DELETE /api/me/setting-values/${id}?`,
    ]);
  });
});
