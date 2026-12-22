/**
 * P8.27 R6: `ui.recent`, a user's own list of recently opened records, and its tenant knob
 * `ui.recent.max`. The list is a user-scoped setting value, readable and writable through
 * `/api/me/setting-values`; a platform or tenant write of it is refused (`allowedScopes: [user]`).
 *
 * Status (2026-12-21): written with the slice, typechecked, not run.
 */
import { expect, test } from '@playwright/test';
import { forSlice } from '../support/slices';
import { wire } from '../../support/wire';
import { WAITS, admin, call, member, need, resourcesOf } from '../support/tenancy';

const VALUES = '/api/me/setting-values';

test.describe('P8.27 recent records', forSlice('p8/27'), () => {
  test('a user stores and reads their own recent list (R6)', async ({ request }) => {
    const someone = need(member, WAITS.member);
    const list = [{ collection: 'accounts', id: wire('rec', '00000000-0000-7000-8000-000000000001') }];
    const written = await call(request, someone, 'POST', VALUES, {
      data: { type: 'setting-values', attributes: { key: 'ui.recent', value: list } },
    });
    expect([200, 201], JSON.stringify(written.body)).toContain(written.status);
    const read = await call(request, someone, 'GET', `${VALUES}?filter[key]=ui.recent`);
    const row = resourcesOf(read).find((item) => item.attributes.key === 'ui.recent');
    expect(row?.attributes.value).toEqual(list);
    // Another user never reads it.
    const other = await call(request, admin, 'GET', `${VALUES}?filter[key]=ui.recent`);
    const theirs = resourcesOf(other).find((item) => item.attributes.key === 'ui.recent');
    expect(theirs?.attributes.value ?? []).not.toEqual(list);
    if (row) await call(request, someone, 'DELETE', `${VALUES}/${row.id}`);
  });

  test('a list over fifty entries or a malformed entry is refused (R6)', async ({ request }) => {
    const someone = need(member, WAITS.member);
    const tooMany = Array.from({ length: 51 }, (_, n) => ({ collection: 'accounts', id: `id-${n}` }));
    const reply = await call(request, someone, 'POST', VALUES, {
      data: { type: 'setting-values', attributes: { key: 'ui.recent', value: tooMany } },
    });
    expect(reply.status).toBe(400);
    const malformed = await call(request, someone, 'POST', VALUES, {
      data: { type: 'setting-values', attributes: { key: 'ui.recent', value: [{ collection: 'accounts' }] } },
    });
    expect(malformed.status).toBe(400);
  });

  test('the recent knob and the locale and self-edit settings are served (R6, R22, R23)', async ({ request }) => {
    for (const key of ['ui.recent.max', 'ui.locales', 'users.self-edit.fields']) {
      const reply = await call(request, admin, 'GET', `/api/settings/${key}`);
      expect(reply.status, `${key}: ${JSON.stringify(reply.body)}`).toBe(200);
    }
  });
});
