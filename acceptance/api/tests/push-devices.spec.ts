/**
 * P8.02 R52, C4: kn-notify's push device registry (specs/p8/02-renderer-apple.md; kn-protocol
 * `openapi/notify/push.yaml`, `schemas/notify/push-device.v1`).
 *
 * A signed-in user registers their own device: `POST /api/notify/push-devices` answers `201` for a
 * new token and `200` for a token of that app id already registered, which moves to the caller.
 * The registry answers only the caller's own devices and never the token. A platform outside the
 * catalog (`apple`) is `400` at its pointer.
 *
 * The cases that register need `native.apple.app-ids` to list the test app id: they set it at the
 * platform scope (PLATFORM_TOKEN, ALLOW_MUTATION=1) and put the old value back. The refusal case
 * needs neither. The move and the 404 need MEMBER_TOKEN, a second user of tenant A.
 */
import { randomBytes } from 'node:crypto';
import { expect, test, type APIRequestContext } from '@playwright/test';
import { forSlice } from '../support/slices';
import {
  ALLOW_MUTATION,
  WAITS,
  admin,
  call,
  errorsOf,
  findSettingValue,
  member,
  need,
  platform,
  removeSettingValue,
  resourceOf,
  resourcesOf,
  writeSettingValue,
  type ApiResult,
  type Client,
} from '../support/tenancy';
import { wire } from '../../support/wire';

const DEVICES = '/api/notify/push-devices';
const APP_IDS = 'native.apple.app-ids';
/** A test app id: no real team or bundle (rule 0). */
const APP = 'ACCTEST001.io.example.kn-acceptance';

function newToken(): string {
  return randomBytes(32).toString('hex');
}

function register(request: APIRequestContext, client: Client, token: string, overrides: Record<string, unknown> = {}): Promise<ApiResult> {
  return call(request, client, 'POST', DEVICES, {
    data: {
      type: 'push-devices',
      attributes: { platform: 'apple', token, environment: 'sandbox', appId: APP, locale: 'en-US', ...overrides },
    },
  });
}

async function deviceIds(request: APIRequestContext, client: Client): Promise<string[]> {
  const list = await call(request, client, 'GET', DEVICES);
  expect(list.status, JSON.stringify(list.body)).toBe(200);
  return resourcesOf(list).map((device) => device.id);
}

test.describe('P8.02 push devices', forSlice('p8/02'), () => {
  test('refuses a platform outside the catalog', async ({ request }) => {
    const reply = await register(request, admin, newToken(), { platform: 'windows' });
    expect(reply.status, JSON.stringify(reply.body)).toBe(400);
    expect(errorsOf(reply)).toEqual(
      expect.arrayContaining([expect.objectContaining({ code: 'enum', source: { pointer: '/data/attributes/platform' } })]),
    );
    // A client id is never taken.
    const withId = await call(request, admin, 'POST', DEVICES, {
      data: { type: 'push-devices', id: wire('pdv', '0192f0c0-0000-7000-8000-000000000000'), attributes: { platform: 'apple', token: newToken(), environment: 'sandbox', appId: APP, locale: 'en' } },
    });
    expect(withId.status).toBe(403);
  });

  test.describe('with the test app in the catalog', () => {
    let previous: unknown = null;
    let created: Array<{ client: Client; id: string }> = [];

    test.beforeAll(async ({ request }) => {
      test.skip(!ALLOW_MUTATION, WAITS.mutation);
      const operator = need(platform, WAITS.platform);
      previous = (await findSettingValue(request, operator, APP_IDS, 'platform'))?.value ?? null;
      const ids = Array.isArray(previous) ? previous.filter((id) => id !== APP) : [];
      const written = await writeSettingValue(request, operator, APP_IDS, [...ids, APP], 'platform');
      expect([200, 201], JSON.stringify(written.body)).toContain(written.status);
      // The setting reaches kn-notify through ConfigChanged: wait until a registration is no longer
      // refused for the app id.
      await expect
        .poll(async () => {
          const probe = await register(request, admin, newToken());
          if (probe.status === 201) created.push({ client: admin, id: resourceOf(probe).id });
          return probe.status;
        }, { timeout: 15_000 })
        .toBe(201);
    });

    test.afterAll(async ({ request }) => {
      if (!ALLOW_MUTATION || platform === null) return;
      for (const { client, id } of created) await call(request, client, 'DELETE', `${DEVICES}/${id}`);
      created = [];
      if (previous === null) await removeSettingValue(request, platform, APP_IDS, 'platform');
      else await writeSettingValue(request, platform, APP_IDS, previous, 'platform');
    });

    test("register the caller's device", async ({ request }) => {
      const token = newToken();
      const reply = await register(request, admin, token);
      expect(reply.status, JSON.stringify(reply.body)).toBe(201);
      const device = resourceOf(reply);
      created.push({ client: admin, id: device.id });
      expect(device.type).toBe('push-devices');
      expect(device.attributes).toMatchObject({ platform: 'apple', environment: 'sandbox', appId: APP, locale: 'en-US' });
      expect(device.attributes).not.toHaveProperty('token');
      expect(JSON.stringify(reply.body)).not.toContain(token);
      expect(reply.headers.location ?? '').toContain(`${DEVICES}/${device.id}`);
      expect(await deviceIds(request, admin)).toContain(device.id);
      // Registering it again is the same device, answered 200.
      const again = await register(request, admin, token, { environment: 'production' });
      expect(again.status).toBe(200);
      expect(resourceOf(again)).toMatchObject({ id: device.id, attributes: { environment: 'production' } });
      // An app id outside the catalog is refused at its pointer and stores nothing.
      const unknown = await register(request, admin, newToken(), { appId: 'ACCTEST002.io.example.other' });
      expect(unknown.status, JSON.stringify(unknown.body)).toBe(422);
      expect(errorsOf(unknown)[0]).toMatchObject({ code: 'PUSH_APP_UNKNOWN', source: { pointer: '/data/attributes/appId' } });
    });

    test('a token re-registered moves to the new caller', async ({ request }) => {
      const other = need(member, WAITS.member);
      const token = newToken();
      const first = await register(request, admin, token);
      expect(first.status, JSON.stringify(first.body)).toBe(201);
      const id = resourceOf(first).id;
      created.push({ client: other, id });
      const moved = await register(request, other, token, { locale: 'de' });
      expect(moved.status, JSON.stringify(moved.body)).toBe(200);
      expect(resourceOf(moved)).toMatchObject({ id, attributes: { locale: 'de' } });
      expect(await deviceIds(request, admin)).not.toContain(id);
      expect(await deviceIds(request, other)).toContain(id);
    });

    test("delete another user's device answers 404", async ({ request }) => {
      const other = need(member, WAITS.member);
      const reply = await register(request, admin, newToken());
      expect(reply.status, JSON.stringify(reply.body)).toBe(201);
      const id = resourceOf(reply).id;
      created.push({ client: admin, id });
      const refused = await call(request, other, 'DELETE', `${DEVICES}/${id}`);
      expect(refused.status, JSON.stringify(refused.body)).toBe(404);
      expect(await deviceIds(request, admin)).toContain(id);
      const deleted = await call(request, admin, 'DELETE', `${DEVICES}/${id}`);
      expect(deleted.status).toBe(204);
      expect(await deviceIds(request, admin)).not.toContain(id);
    });
  });

  // P10.13 R39: an android device registers with its application id; its environment is production.
  test('an android device needs the production environment', async ({ request }) => {
    const reply = await register(request, admin, 'f'.repeat(163), {
      platform: 'android',
      environment: 'sandbox',
      appId: 'io.example.kn.acceptance',
    });
    expect(reply.status, JSON.stringify(reply.body)).toBe(400);
    expect(errorsOf(reply)).toEqual(
      expect.arrayContaining([expect.objectContaining({ source: { pointer: '/data/attributes/environment' } })]),
    );
  });
});
