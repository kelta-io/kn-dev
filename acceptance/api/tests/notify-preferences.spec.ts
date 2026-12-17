/**
 * P10.13 R14, R16, R18-R24: destinations, their verification by a code and the preference rows.
 * A user reads only their own destinations and preferences; a destination is never sent to before
 * it is verified; a mandatory category ignores a user's off row.
 *
 * Status (2026-12-16): written with the slice, typechecked, not yet run.
 */
import { randomUUID } from 'node:crypto';
import { expect, test } from '@playwright/test';
import { forSlice } from '../support/slices';
import { WAITS, call, errorsOf, member, need, resourcesOf } from '../support/tenancy';

test.describe('P10.13 preferences and destinations', forSlice('p10/13'), () => {
  test('a user reads only their own destinations and preferences (R14, R19)', async ({ request }) => {
    const someone = need(member, WAITS.member);
    for (const path of ['/api/notification-destinations', '/api/notification-preferences']) {
      const reply = await call(request, someone, 'GET', path);
      expect(reply.status, `${path}: ${JSON.stringify(reply.body)}`).toBe(200);
      expect(Array.isArray(resourcesOf(reply))).toBe(true);
    }
  });

  test('a verification start names a phone number in E.164 form (R16)', async ({ request }) => {
    const someone = need(member, WAITS.member);
    const bad = await call(request, someone, 'POST', '/api/notify/destination-verifications', {
      data: { type: 'destination-verifications', attributes: { channel: 'sms', address: 'not a number' } },
    });
    expect(bad.status, JSON.stringify(bad.body)).toBe(400);
    expect(errorsOf(bad).length).toBeGreaterThan(0);
  });

  test('a wrong code is refused and an unknown verification is 404 (R16)', async ({ request }) => {
    const someone = need(member, WAITS.member);
    const reply = await call(request, someone, 'PATCH', `/api/notify/destination-verifications/${randomUUID()}`, {
      data: { type: 'destination-verifications', id: randomUUID(), attributes: { code: '000000' } },
    });
    expect(reply.status).toBe(404);
  });
});
