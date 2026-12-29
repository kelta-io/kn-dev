/**
 * P6.14 browser push (specs/p6/14-browser-push-alerting.md R1–R7, R10–R16 and
 * 14-browser-enrollment-authority.md; kn-protocol `openapi/notify/push.yaml`).
 *
 * A member signed in through a connected app enrolls browsers, and one send reaches each of them
 * through the push service stand-in, which checks the VAPID signature and decrypts the payload. No
 * case ever contacts a real push service: the stand-in is the stack's whole provider list.
 *
 * Needs ALLOW_MUTATION=1, OIDC_ISSUER_BASE and PUSH_STAND_IN_URL (../support/web-push.ts). A case
 * that cannot reach the stand-in fails; it is never skipped.
 */
import { randomBytes } from 'node:crypto';
import { expect, test, type APIRequestContext } from '@playwright/test';
import { storedId } from '../../support/wire';
import { forSlice } from '../support/slices';
import {
  admin,
  call,
  deactivateUser,
  errorsOf,
  expectError,
  findSettingValue,
  need,
  removeSettingValue,
  resourceOf,
  resourcesOf,
  tenantB,
  token,
  WAITS,
  writeSettingValue,
  type Client,
} from '../support/tenancy';
import {
  DEVICES,
  dropApp,
  enroll,
  enrolled,
  expectNoMaterial,
  newBrowser,
  newMember,
  signInThrough,
  webApp,
  type BrowserStandIn,
  type Member,
  type Received,
  type WebApp,
} from '../support/web-push';

const TTL = 'notify.push.web.ttl-seconds';
const ENABLED = 'notify.push.enabled';

async function deviceIds(request: APIRequestContext, client: Client): Promise<string[]> {
  const list = await call(request, client, 'GET', DEVICES);
  expect(list.status, JSON.stringify(list.body)).toBe(200);
  return resourcesOf(list).map((device) => device.id);
}

test.describe('P6.14 browser push', forSlice('p6/14'), () => {
  test.describe.configure({ mode: 'serial' });

  let app: WebApp;
  let person: Member;
  let peer: Member;
  let member: Client;
  let template: string;
  const templates: string[] = [];

  /** A push-only template whose category a member cannot switch off. */
  async function newTemplate(request: APIRequestContext, push: Record<string, string>): Promise<string> {
    const key = `acceptance.p614_${token()}`;
    const made = await call(request, admin, 'POST', '/api/message-templates', {
      data: {
        type: 'message-templates',
        attributes: {
          key,
          locale: 'en',
          name: key,
          subject: 'Case {{ caseId }}',
          html: '<p>Case {{ caseId }}</p>',
          text: 'Case {{ caseId }}',
          variables: { type: 'object', additionalProperties: false, required: ['caseId'], properties: { caseId: { type: 'string', maxLength: 100 } } },
          category: 'account',
          channels: { push },
        },
      },
    });
    expect(made.status, JSON.stringify(made.body)).toBe(201);
    templates.push(resourceOf(made).id);
    return key;
  }

  /** Sends to `recipient` on the push channel; answers the push delivery's id and status. The send takes the user's stored UUID. */
  async function send(request: APIRequestContext, recipient: string, templateKey = template, caseId = token()): Promise<Record<string, unknown>> {
    const reply = await call(request, admin, 'POST', '/api/notify/notifications', {
      data: {
        type: 'notifications-send',
        attributes: { templateKey, channels: ['push'], variables: { caseId } },
        relationships: { recipient: { data: { type: 'users', id: storedId('usr', recipient) } } },
      },
    });
    expect(reply.status, JSON.stringify(reply.body)).toBe(201);
    const deliveries = resourceOf(reply).attributes.deliveries as Record<string, unknown>[];
    expect(deliveries.map((delivery) => delivery.channel)).toEqual(['push']);
    return deliveries[0];
  }

  /** Waits for the browser's `count`th message and answers every one. */
  async function messages(browser: BrowserStandIn, count: number): Promise<Received[]> {
    await expect.poll(async () => (await browser.received()).length, { timeout: 30_000 }).toBeGreaterThanOrEqual(count);
    return browser.received();
  }

  async function clear(request: APIRequestContext, client: Client): Promise<void> {
    for (const id of await deviceIds(request, client)) await call(request, client, 'DELETE', `${DEVICES}/${id}`);
  }

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(120_000);
    app = await webApp(request);
    person = await newMember(playwright, request);
    peer = await newMember(playwright, request);
    member = await signInThrough(playwright, app, person);
    template = await newTemplate(request, { title: 'Case {{ caseId }}', body: 'It is open', webPath: '/cases/{{ caseId }}' });
  });

  test.afterEach(async ({ request }) => {
    if (member !== undefined) await clear(request, member);
  });

  test.afterAll(async ({ request }) => {
    for (const id of templates) await call(request, admin, 'DELETE', `/api/message-templates/${id}`);
    for (const user of [person, peer]) if (user !== undefined) await deactivateUser(request, user.id);
    await dropApp(request, app ?? null);
  });

  test("the app's member reads its public key and nobody else does", async ({ request }) => {
    const path = `/api/notify/web-push-keys/${app.clientId}`;
    const reply = await call(request, member, 'GET', path);
    expect(reply.status, JSON.stringify(reply.body)).toBe(200);
    expect(resourceOf(reply).attributes).toMatchObject({ keyVersion: app.keyVersion, publicKey: app.publicKey });
    expect(JSON.stringify(reply.body)).not.toMatch(/private/i);
    // A session that did not come through the app gets the answer of an app that has no key.
    expect((await call(request, admin, 'GET', path)).status).toBe(404);
    const other = await call(request, member, 'GET', `/api/notify/web-push-keys/kca_${'0'.repeat(26)}`);
    expect(other.status).toBe(404);
  });

  test('a member whose only device is a browser gets one push', async ({ request }) => {
    const before = await send(request, person.id);
    expect(before, 'no device yet').toMatchObject({ status: 'SKIPPED', skipReason: 'NO_DESTINATION' });
    const browser = await newBrowser();
    await enrolled(request, member, app, browser);
    expect(await send(request, person.id)).toMatchObject({ status: 'QUEUED' });
    const [message] = await messages(browser, 1);
    expect(message.status).toBe(201);
    expect(message.vapid).toMatchObject({ aud: 'https://push.stand-in.test', sub: 'mailto:push@example.test', key: app.publicKey });
    // Nothing repeats it: a second worker tick would have sent by now.
    await new Promise((resolve) => setTimeout(resolve, 3000));
    expect(await browser.received()).toHaveLength(1);
  });

  test("the payload carries the template's path", async ({ request }) => {
    const browser = await newBrowser();
    await enrolled(request, member, app, browser);
    await send(request, person.id, template, 'c-42');
    const [message] = await messages(browser, 1);
    expect(message.payload).toEqual({
      messageId: expect.stringMatching(/^[0-9a-f-]{36}$/),
      title: 'Case c-42',
      body: 'It is open',
      route: '/cases/c-42',
    });
    // A path that leaves the app's origin becomes its root, and the message still goes.
    const escaping = await newTemplate(request, { title: 'Case', body: '{{ caseId }}', webPath: '/{{ caseId }}' });
    await send(request, person.id, escaping, '/other.example.test/x');
    expect((await messages(browser, 2))[1].payload).toMatchObject({ route: '/' });
  });

  test("the time to live is the setting's", async ({ request }) => {
    const browser = await newBrowser();
    await enrolled(request, member, app, browser);
    const previous = (await findSettingValue(request, admin, TTL))?.value ?? null;
    try {
      const written = await writeSettingValue(request, admin, TTL, 120);
      expect([200, 201], JSON.stringify(written.body)).toContain(written.status);
      // The value reaches each replica's worker through ConfigChanged.
      let sent = 0;
      await expect
        .poll(async () => {
          await send(request, person.id);
          sent += 1;
          return (await messages(browser, sent)).at(-1)?.ttl;
        }, { timeout: 30_000 })
        .toBe(120);
    } finally {
      if (previous === null) await removeSettingValue(request, admin, TTL);
      else await writeSettingValue(request, admin, TTL, previous);
    }
    const tooLong = await writeSettingValue(request, admin, TTL, 86_401);
    expect(tooLong.status, JSON.stringify(tooLong.body)).toBe(400);
  });

  test('a gone browser is removed and the others still get it', async ({ request }) => {
    const [gone, slow, kept] = [await newBrowser(), await newBrowser(), await newBrowser()];
    const goneDevice = await enrolled(request, member, app, gone);
    const slowDevice = await enrolled(request, member, app, slow);
    const keptDevice = await enrolled(request, member, app, kept);
    await gone.answer({ status: 410 });
    await slow.answer({ status: 503, times: 1, retryAfter: 1 });
    await send(request, person.id);
    await messages(kept, 1);
    await expect.poll(() => deviceIds(request, member), { timeout: 30_000 }).not.toContain(goneDevice.id);
    expect((await deviceIds(request, member)).sort()).toEqual([keptDevice.id, slowDevice.id].sort());
    // One browser took it, so the message is sent: nobody is asked again, the busy one included.
    await new Promise((resolve) => setTimeout(resolve, 5000));
    expect((await slow.received()).map((message) => message.status)).toEqual([503]);
    expect(await kept.received()).toHaveLength(1);
    expect(await gone.received()).toHaveLength(1);
  });

  test('a busy push service is asked again when no device took the message', async ({ request }) => {
    // The first retry comes after notify.delivery.backoff-seconds, a minute by default.
    test.setTimeout(150_000);
    const busy = await newBrowser();
    await enrolled(request, member, app, busy);
    await busy.answer({ status: 503, times: 1, retryAfter: 1 });
    await send(request, person.id);
    await expect.poll(async () => (await busy.received()).map((message) => message.status), { timeout: 90_000 }).toEqual([503, 201]);
  });

  test("a re-enrolled browser survives the old revision's 410", async ({ request }) => {
    const browser = await newBrowser();
    const device = await enrolled(request, member, app, browser);
    // The push service takes the message, and its `410` arrives after the browser signed up again.
    await browser.answer({ status: 410, times: 1, delayMs: 3000 });
    await send(request, person.id);
    await messages(browser, 1);
    const again = await enroll(request, member, app, browser.subscription);
    expect(again.status, JSON.stringify(again.body)).toBe(200);
    expect(resourceOf(again).id).toBe(device.id);
    await new Promise((resolve) => setTimeout(resolve, 5000));
    expect(await deviceIds(request, member)).toEqual([device.id]);
    const before = (await browser.received()).length;
    await send(request, person.id);
    expect((await messages(browser, before + 1)).at(-1)?.status).toBe(201);
  });

  test('a subscription at an unlisted service is 422 and stores nothing', async ({ request }) => {
    const { subscription } = await newBrowser();
    // The three real services are unlisted here too: the stand-in is the whole list (R16).
    for (const host of ['push.example.test', 'fcm.googleapis.com', 'web.push.apple.com']) {
      const refused = await enroll(request, member, app, { ...subscription, endpoint: `https://${host}/push/${randomBytes(32).toString('base64url')}` });
      expectError(refused, 422, 'PUSH_PROVIDER_UNSUPPORTED');
      expect(JSON.stringify(refused.body)).not.toContain(host);
    }
    for (const endpoint of ['http://push.stand-in.test/push/x', 'https://user@push.stand-in.test/push/x', 'https://127.0.0.1/push/x']) {
      const bad = await enroll(request, member, app, { ...subscription, endpoint });
      expect(bad.status, `${endpoint}: ${JSON.stringify(bad.body)}`).toBe(400);
    }
    expect(await deviceIds(request, member)).toEqual([]);
  });

  test('a registration is closed and names the current key', async ({ request }) => {
    const { subscription } = await newBrowser();
    const stale = await enroll(request, member, app, subscription, { keyVersion: 'v-other' });
    expectError(stale, 409, 'PUSH_KEY_STALE', 'keyVersion');
    for (const extra of [{ memberId: peer.id }, { token: 'a'.repeat(64) }, { environment: 'production' }]) {
      expect((await enroll(request, member, app, subscription, extra)).status, JSON.stringify(extra)).toBe(400);
    }
    const foreign = await enroll(request, member, app, subscription, { appId: `kca_${'0'.repeat(26)}` });
    expect([400, 403, 422], JSON.stringify(foreign.body)).toContain(foreign.status);
    // A session outside the app, and nobody at all.
    const outside = await enroll(request, admin, app, subscription);
    expectError(outside, 422, 'PUSH_APP_UNKNOWN');
    expect((await enroll(request, { ...admin, token: null }, app, subscription)).status).toBe(401);
    for (const reply of [stale, foreign, outside]) expectNoMaterial(reply, subscription);
    expect(await deviceIds(request, member)).toEqual([]);
  });

  test('a browser moves to the member who signs in on it, and only its owner removes it', async ({ playwright, request }) => {
    const other = await signInThrough(playwright, app, peer);
    const browser = await newBrowser();
    const device = await enrolled(request, member, app, browser);
    expect(await deviceIds(request, other)).toEqual([]);
    expect((await call(request, other, 'DELETE', `${DEVICES}/${device.id}`)).status).toBe(404);
    const moved = await enroll(request, other, app, browser.subscription, { locale: 'de' });
    expect(moved.status, JSON.stringify(moved.body)).toBe(200);
    expect(resourceOf(moved)).toMatchObject({ id: device.id, attributes: { locale: 'de' } });
    expect(await deviceIds(request, member)).toEqual([]);
    expect(await deviceIds(request, other)).toEqual([device.id]);
    expect(await send(request, person.id)).toMatchObject({ status: 'SKIPPED', skipReason: 'NO_DESTINATION' });
    expect((await call(request, other, 'DELETE', `${DEVICES}/${device.id}`)).status).toBe(204);
    expect(await deviceIds(request, other)).toEqual([]);
    expect(await browser.received()).toEqual([]);
  });

  test("another app and another tenant never see the app's browsers", async ({ playwright, request }) => {
    test.setTimeout(90_000);
    const second = await webApp(request);
    try {
      const browser = await newBrowser();
      const first = await enrolled(request, member, app, browser);
      const elsewhere = await signInThrough(playwright, second, person);
      expect(await deviceIds(request, elsewhere)).toEqual([]);
      const device = await enrolled(request, elsewhere, second, browser);
      expect(device.id).not.toBe(first.id);
      expect(await deviceIds(request, elsewhere)).toEqual([device.id]);
      expect(await deviceIds(request, member)).toEqual([first.id]);
      expect((await call(request, elsewhere, 'DELETE', `${DEVICES}/${first.id}`)).status).toBe(404);
      const foreigner = need(tenantB, WAITS.tenantB);
      expect((await call(request, foreigner, 'DELETE', `${DEVICES}/${first.id}`)).status).toBe(404);
      const crossed = await enroll(request, { ...member, base: foreigner.base }, app, browser.subscription);
      expect([401, 403, 404], JSON.stringify(crossed.body)).toContain(crossed.status);
      await clear(request, elsewhere);
    } finally {
      await dropApp(request, second);
    }
  });

  test('a member keeps at most twenty devices', async ({ request }) => {
    test.setTimeout(120_000);
    for (let count = 0; count < 20; count += 1) await enrolled(request, member, app, await newBrowser());
    const over = await enroll(request, member, app, (await newBrowser()).subscription);
    expectError(over, 409, 'PUSH_DEVICE_LIMIT');
    expect(await deviceIds(request, member)).toHaveLength(20);
  });

  test('push turned off refuses an enrollment and keeps the list readable', async ({ request }) => {
    const browser = await newBrowser();
    const device = await enrolled(request, member, app, browser);
    const previous = (await findSettingValue(request, admin, ENABLED))?.value ?? null;
    try {
      const written = await writeSettingValue(request, admin, ENABLED, false);
      expect([200, 201], JSON.stringify(written.body)).toContain(written.status);
      const fresh = await newBrowser();
      await expect
        .poll(async () => errorsOf(await enroll(request, member, app, fresh.subscription))[0]?.code, { timeout: 15_000 })
        .toBe('PUSH_DISABLED');
      expect(await deviceIds(request, member)).toContain(device.id);
      expect((await call(request, member, 'DELETE', `${DEVICES}/${device.id}`)).status).toBe(204);
    } finally {
      if (previous === null) await removeSettingValue(request, admin, ENABLED);
      else await writeSettingValue(request, admin, ENABLED, previous);
      // The next case, and the native push cases, need push back on.
      await expect
        .poll(async () => (await enroll(request, member, app, (await newBrowser()).subscription)).status, { timeout: 15_000 })
        .toBe(201);
    }
  });

  test("a retired key still delivers and a deactivated one does not", async ({ request }) => {
    const browser = await newBrowser();
    await enrolled(request, member, app, browser);
    const path = `/api/credentials/${app.key.id}`;
    const change = async (attributes: Record<string, unknown>) => {
      const reply = await call(request, admin, 'PATCH', path, { data: { type: 'credentials', id: app.key.id, attributes } });
      expect(reply.status, JSON.stringify(reply.body)).toBe(200);
    };
    const properties = app.key.attributes.properties as Record<string, unknown>;
    await change({ properties: { ...properties, state: 'retiring' } });
    const late = await enroll(request, member, app, (await newBrowser()).subscription);
    expect([403, 409], JSON.stringify(late.body)).toContain(late.status);
    await send(request, person.id);
    await messages(browser, 1);
    await change({ active: false });
    await send(request, person.id);
    await new Promise((resolve) => setTimeout(resolve, 5000));
    expect(await browser.received()).toHaveLength(1);
  });
});
