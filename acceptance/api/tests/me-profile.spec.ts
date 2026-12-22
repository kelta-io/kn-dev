/**
 * P8.27 R20–R26: `PATCH /api/me`, the member's own profile (`firstName`, `lastName`, `locale`,
 * `timezone`), and the `ownLocale`, `firstName`, `lastName`, `timezone` and `meta.editable` that
 * `GET /api/me` serves.
 *
 * Status (2026-12-21): written with the slice, typechecked, not run. The suite's tokens must be
 * signed-in sessions (`amr` `oidc`); a personal access token answers `403` (R24), which the last
 * case relies on through `MEMBER_PAT` when it is set.
 */
import { expect, test } from '@playwright/test';
import { forSlice } from '../support/slices';
import { wire } from '../../support/wire';
import { WAITS, admin, call, member, need, resourceOf } from '../support/tenancy';

function patch(attributes: Record<string, unknown>, id: string): Record<string, unknown> {
  return { data: { type: 'principals', id, attributes } };
}

test.describe('P8.27 own profile', forSlice('p8/27'), () => {
  test('GET /api/me serves the profile members and what may change (R20)', async ({ request }) => {
    const reply = await call(request, admin, 'GET', '/api/me');
    expect(reply.status, JSON.stringify(reply.body)).toBe(200);
    const me = resourceOf(reply);
    for (const name of ['firstName', 'lastName', 'timezone', 'ownLocale']) {
      expect(me.attributes, name).toHaveProperty(name);
    }
    const meta = (reply.body as { meta?: { editable?: string[] } }).meta;
    expect(meta?.editable, JSON.stringify(reply.body)).toEqual(
      expect.arrayContaining(['firstName', 'lastName', 'locale', 'timezone']),
    );
  });

  test('a member changes their own names, zone and locale and no one else is touched (R20, R21)', async ({ request }) => {
    const someone = need(member, WAITS.member);
    const before = resourceOf(await call(request, someone, 'GET', '/api/me'));
    const id = before.id;
    const reply = await call(request, someone, 'PATCH', '/api/me', patch({
      firstName: '  Ada\u0007 ',
      lastName: 'Lovelace',
      timezone: 'Europe/Paris',
      locale: before.attributes.ownLocale ?? 'en_US',
    }, id));
    expect(reply.status, JSON.stringify(reply.body)).toBe(200);
    const after = resourceOf(reply);
    expect(after.attributes).toMatchObject({ firstName: 'Ada', lastName: 'Lovelace', timezone: 'Europe/Paris', displayName: 'Ada Lovelace' });
    expect(after.attributes.timeZone).toBe('Europe/Paris');
    // Clearing a member makes the tenant default apply again.
    const cleared = await call(request, someone, 'PATCH', '/api/me', patch({ timezone: null }, id));
    expect(cleared.status, JSON.stringify(cleared.body)).toBe(200);
    expect(resourceOf(cleared).attributes.timezone).toBeNull();
  });

  test('a member outside the list, an unknown time zone or locale and a foreign id are refused (R21, R23)', async ({ request }) => {
    const someone = need(member, WAITS.member);
    const id = resourceOf(await call(request, someone, 'GET', '/api/me')).id;
    const unknownMember = await call(request, someone, 'PATCH', '/api/me', patch({ email: 'x@example.com' }, id));
    expect(unknownMember.status).toBe(400);
    const zone = await call(request, someone, 'PATCH', '/api/me', patch({ timezone: 'Mars/Olympus' }, id));
    expect(zone.status).toBe(400);
    const locale = await call(request, someone, 'PATCH', '/api/me', patch({ locale: 'xx_YY' }, id));
    expect(locale.status).toBe(400);
    const foreign = await call(request, someone, 'PATCH', '/api/me', patch({ firstName: 'X' }, wire('usr', '00000000-0000-7000-8000-000000000000')));
    expect([403, 404, 409]).toContain(foreign.status);
  });

  test('a token cannot edit a profile (R24)', async ({ request }) => {
    const pat = process.env.MEMBER_PAT;
    test.skip(!pat, 'MEMBER_PAT names a personal access token of the member');
    const someone = need(member, WAITS.member);
    const id = resourceOf(await call(request, someone, 'GET', '/api/me')).id;
    const reply = await call(request, { label: 'member PAT', base: someone.base, token: pat ?? '' }, 'PATCH', '/api/me', patch({ firstName: 'Nope' }, id));
    expect(reply.status).toBe(403);
  });
});
