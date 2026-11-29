/**
 * P8.03 — the device authorization grant (spec: kn-dev/specs/p8/03-native-auth.md, R16–R19;
 * RFC 8628): the codes, the approval by a signed-in user's code-flow token, the polls and the
 * one-time redemption. Every case is tagged for p8/03 (`forSlice`).
 * Environment: ../support/native.ts; the approver is the platform SPA (OIDC_SPA_*).
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  Browser,
  WAITS_09B,
  cookieClient,
  cookieOrigin,
  cookieSignIn,
  expectInvalidGrant,
  need,
  oauthError,
  userinfo,
  type Fetched,
} from '../support/sessions';
import { forSlice } from '../support/slices';
import { DpopKey, NATIVE_CLIENT_ID, attributesOf, decide, deviceAuthorization, pollDevice } from '../support/native';

type Playwright = Parameters<typeof Browser.open>[0];

const USER_CODE = /^[BCDFGHJKLMNPQRSTVWXZ]{4}-[BCDFGHJKLMNPQRSTVWXZ]{4}$/;

interface Issued {
  readonly deviceCode: string;
  readonly userCode: string;
  readonly answer: Fetched;
}

async function issue(request: APIRequestContext, key: DpopKey): Promise<Issued> {
  const answer = await deviceAuthorization(request, { client_id: NATIVE_CLIENT_ID, dpop_jkt: key.jkt });
  expect(answer.status, answer.text.slice(0, 300)).toBe(200);
  return { deviceCode: String(answer.json.device_code), userCode: String(answer.json.user_code), answer };
}

/** A first-party code-flow access token of the test user (the platform SPA). */
async function approver(playwright: Playwright): Promise<string> {
  const client = need(cookieClient, WAITS_09B.cookie);
  const browser = await Browser.open(playwright);
  try {
    const { answer } = await cookieSignIn(browser, client, cookieOrigin(client));
    expect(answer.status, answer.text.slice(0, 300)).toBe(200);
    return String(answer.json.access_token);
  } finally {
    await browser.dispose();
  }
}

test.describe('P8.03 device grant', forSlice('p8/03'), () => {
  test('device_authorization answers the RFC 8628 fields', async ({ request }) => {
    const { answer } = await issue(request, new DpopKey());
    expect(answer.headers['cache-control'] ?? '').toContain('no-store');
    for (const field of ['device_code', 'user_code', 'verification_uri', 'verification_uri_complete']) {
      expect(typeof answer.json[field], field).toBe('string');
    }
    expect(Number(answer.json.expires_in)).toBeGreaterThan(0);
    expect(Number(answer.json.interval)).toBeGreaterThan(0);
    expect(String(answer.json.verification_uri)).toMatch(/\/account\/devices\/approve$/);
    expect(String(answer.json.verification_uri_complete)).toBe(`${String(answer.json.verification_uri)}?code=${String(answer.json.user_code)}`);
  });

  test('a client without deviceGrant is invalid_client', async ({ request }) => {
    const client = need(cookieClient, WAITS_09B.cookie);
    const answer = await deviceAuthorization(request, { client_id: client.clientId, dpop_jkt: new DpopKey().jkt });
    expect(answer.status).toBe(401);
    expect(oauthError(answer)).toBe('invalid_client');
  });

  test('the user code is 8 letters of the base-20 set', async ({ request }) => {
    for (let i = 0; i < 5; i += 1) {
      expect((await issue(request, new DpopKey())).userCode).toMatch(USER_CODE);
    }
  });

  test("approve with the user's code-flow token", async ({ playwright, request }) => {
    const key = new DpopKey();
    const { userCode } = await issue(request, key);
    const decided = await decide(request, await approver(playwright), userCode, 'approve');
    expect(decided.status, JSON.stringify(decided.body).slice(0, 300)).toBe(201);
    const data = decided.body.data as Record<string, unknown>;
    expect(data.type).toBe('device-approvals');
    expect(attributesOf(data).decision).toBe('approve');
  });

  test('an unknown or expired code is 404', async ({ playwright, request }) => {
    const decided = await decide(request, await approver(playwright), 'BCDF-GHJK', 'approve');
    expect(decided.status).toBe(404);
  });

  test('a decided code cannot be decided again', async ({ playwright, request }) => {
    const token = await approver(playwright);
    const { userCode } = await issue(request, new DpopKey());
    expect((await decide(request, token, userCode, 'deny')).status).toBe(201);
    expect((await decide(request, token, userCode, 'approve')).status).toBe(404);
  });

  test('pending, slow_down and access_denied', async ({ playwright, request }) => {
    const key = new DpopKey();
    const { deviceCode, userCode } = await issue(request, key);
    expect(oauthError(await pollDevice(request, deviceCode, key))).toBe('authorization_pending');
    expect(oauthError(await pollDevice(request, deviceCode, key))).toBe('slow_down');
    expect((await decide(request, await approver(playwright), userCode, 'deny')).status).toBe(201);
    expect(oauthError(await pollDevice(request, deviceCode, key))).toBe('access_denied');
  });

  test('an approved code redeems once and the second redemption revokes', async ({ playwright, request }) => {
    const key = new DpopKey();
    const { deviceCode, userCode } = await issue(request, key);
    expect((await decide(request, await approver(playwright), userCode, 'approve')).status).toBe(201);
    const redeemed = await pollDevice(request, deviceCode, key);
    expect(redeemed.status, redeemed.text.slice(0, 300)).toBe(200);
    expect(typeof redeemed.json.refresh_token).toBe('string');
    const access = String(redeemed.json.access_token);
    expectInvalidGrant(await pollDevice(request, deviceCode, key));
    expect((await userinfo(request, access)).status).toBe(401);
  });

  test("another key's proof is invalid_grant", async ({ playwright, request }) => {
    const key = new DpopKey();
    const { deviceCode, userCode } = await issue(request, key);
    expect((await decide(request, await approver(playwright), userCode, 'approve')).status).toBe(201);
    expectInvalidGrant(await pollDevice(request, deviceCode, new DpopKey()));
  });

  test('the device grant with kelta-platform is unauthorized_client', async ({ request }) => {
    const client = need(cookieClient, WAITS_09B.cookie);
    const key = new DpopKey();
    const { deviceCode } = await issue(request, key);
    const answer = await pollDevice(request, deviceCode, key, client.clientId);
    expect(answer.status).toBe(400);
    expect(oauthError(answer)).toBe('unauthorized_client');
  });
});
