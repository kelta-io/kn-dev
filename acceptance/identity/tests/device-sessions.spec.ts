/**
 * P8.03 — device sessions and sign out everywhere (spec: kn-dev/specs/p8/03-native-auth.md,
 * R20–R23): `GET`/`DELETE I/device-sessions[/{id}]` and `POST I/user-sign-outs`, called with a
 * first-party code-flow token through the edge. Every case is tagged for p8/03 (`forSlice`).
 * Environment: ../support/native.ts; the caller is the platform SPA (OIDC_SPA_*).
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  Browser,
  WAITS_09B,
  adminForMutation,
  codeFlow,
  cookieClient,
  cookieOrigin,
  cookieRedeem,
  edgeChecks,
  expectInvalidGrant,
  need,
  newUser,
  refusedAtEdge,
  silentCode,
  type Credentials,
} from '../support/sessions';
import { forSlice } from '../support/slices';
import {
  DpopKey,
  NATIVE_APP_SCHEME,
  NATIVE_CLIENT_ID,
  WAITS_P8,
  attributesOf,
  identityApi,
  nativeRedeem,
  nativeRedirect,
  nativeRefresh,
  nextRefresh,
  rows,
} from '../support/native';

type Playwright = Parameters<typeof Browser.open>[0];

interface Native {
  readonly refreshToken: string;
  readonly accessToken: string;
}

async function nativeSignIn(playwright: Playwright, key: DpopKey, credentials?: Credentials): Promise<Native> {
  const scheme = need(NATIVE_APP_SCHEME, WAITS_P8.scheme);
  const browser = await Browser.open(playwright);
  try {
    const flow = await codeFlow(
      browser,
      { clientId: NATIVE_CLIENT_ID, redirectUri: nativeRedirect(scheme), extra: [['dpop_jkt', key.jkt]] },
      credentials,
    );
    const answer = await nativeRedeem(browser.request, flow.code, flow.verifier, flow.params.redirectUri, key);
    return { refreshToken: nextRefresh(answer), accessToken: String(answer.json.access_token) };
  } finally {
    await browser.dispose();
  }
}

/** A web sign-in of the platform SPA in `browser`: its access token. */
async function webSignIn(browser: Browser, credentials?: Credentials): Promise<string> {
  const client = need(cookieClient, WAITS_09B.cookie);
  const flow = await codeFlow(browser, { clientId: client.clientId, redirectUri: client.redirectUri }, credentials);
  const answer = await cookieRedeem(browser, flow, cookieOrigin(client));
  expect(answer.status, answer.text.slice(0, 300)).toBe(200);
  return String(answer.json.access_token);
}

async function sessions(request: APIRequestContext, token: string, user?: string) {
  const query = user === undefined ? '' : `?filter%5Buser%5D=${user}`;
  return rows(await identityApi(request, token, 'GET', `/device-sessions${query}`));
}

test.describe('P8.03 device sessions', forSlice('p8/03'), () => {
  test("lists the caller's first-party families with current marked", async ({ playwright, request }) => {
    const browser = await Browser.open(playwright);
    try {
      const native = await nativeSignIn(playwright, new DpopKey());
      const token = await webSignIn(browser);
      const listed = await sessions(request, token);
      const current = listed.filter((row) => attributesOf(row).current === true);
      expect(current.length, JSON.stringify(listed).slice(0, 600)).toBe(1);
      expect(attributesOf(current[0]).clientId).toBe(cookieClient?.clientId);
      expect(listed.some((row) => attributesOf(row).clientId === NATIVE_CLIENT_ID)).toBe(true);
      const own = await sessions(request, native.accessToken);
      expect(own.find((row) => attributesOf(row).current === true && attributesOf(row).clientId === NATIVE_CLIENT_ID)).toBeDefined();
      for (const row of listed) {
        expect(attributesOf(row)).not.toHaveProperty('dpopJkt');
      }
    } finally {
      await browser.dispose();
    }
  });

  test('delete revokes the family and its refresh is invalid_grant', async ({ playwright, request }) => {
    const key = new DpopKey();
    const native = await nativeSignIn(playwright, key);
    const browser = await Browser.open(playwright);
    try {
      const token = await webSignIn(browser);
      const own = await sessions(request, native.accessToken);
      const row = own.find((r) => attributesOf(r).current === true);
      expect(row).toBeDefined();
      const deleted = await identityApi(request, token, 'DELETE', `/device-sessions/${String(row?.id)}`);
      expect(deleted.status, JSON.stringify(deleted.body).slice(0, 300)).toBe(204);
      expectInvalidGrant(await nativeRefresh(request, native.refreshToken, key));
      if (edgeChecks()) {
        await refusedAtEdge(request, native.accessToken);
      }
    } finally {
      await browser.dispose();
    }
  });

  test('deleting a web grant ends its browser session', async ({ playwright, request }) => {
    const client = need(cookieClient, WAITS_09B.cookie);
    const web = await Browser.open(playwright);
    try {
      const webToken = await webSignIn(web);
      const native = await nativeSignIn(playwright, new DpopKey());
      const row = (await sessions(request, webToken)).find((r) => attributesOf(r).current === true);
      const deleted = await identityApi(request, native.accessToken, 'DELETE', `/device-sessions/${String(row?.id)}`);
      expect(deleted.status).toBe(204);
      expect(await silentCode(web, client), 'the browser session ended').toBe(false);
    } finally {
      await web.dispose();
    }
  });

  test("another user's session is 404 without MANAGE_USERS", async ({ playwright, request }) => {
    const other = await newUser(playwright, request, adminForMutation());
    const mine = await nativeSignIn(playwright, new DpopKey());
    const theirs = await nativeSignIn(playwright, new DpopKey(), { username: other.email, password: other.password });
    const row = (await sessions(request, mine.accessToken)).find((r) => attributesOf(r).current === true);
    const refused = await identityApi(request, theirs.accessToken, 'DELETE', `/device-sessions/${String(row?.id)}`);
    expect(refused.status).toBe(404);
    expect((await identityApi(request, theirs.accessToken, 'GET', `/device-sessions/${String(row?.id)}`)).status).toBe(404);
  });

  test('an admin with MANAGE_USERS lists and deletes', async ({ playwright, request }) => {
    const other = await newUser(playwright, request, adminForMutation());
    const key = new DpopKey();
    const theirs = await nativeSignIn(playwright, key, { username: other.email, password: other.password });
    const browser = await Browser.open(playwright);
    try {
      const adminToken = await webSignIn(browser);
      const listed = await sessions(request, adminToken, other.id);
      expect(listed.length).toBe(1);
      const deleted = await identityApi(request, adminToken, 'DELETE', `/device-sessions/${String(listed[0].id)}`);
      expect(deleted.status).toBe(204);
      expectInvalidGrant(await nativeRefresh(request, theirs.refreshToken, key));
    } finally {
      await browser.dispose();
    }
  });

  test('sign out everywhere keeps the current grant', async ({ playwright, request }) => {
    const other = await newUser(playwright, request, adminForMutation());
    const credentials = { username: other.email, password: other.password };
    const key = new DpopKey();
    const native = await nativeSignIn(playwright, key, credentials);
    const browser = await Browser.open(playwright);
    try {
      const token = await webSignIn(browser, credentials);
      const signedOut = await identityApi(request, token, 'POST', '/user-sign-outs', {
        data: { type: 'user-sign-outs', attributes: { userId: other.id } },
      });
      expect(signedOut.status, JSON.stringify(signedOut.body).slice(0, 300)).toBe(201);
      expect(attributesOf(signedOut.body.data as Record<string, unknown>).grantsRevoked).toBe(1);
      expectInvalidGrant(await nativeRefresh(request, native.refreshToken, key));
      expect((await sessions(request, token)).length).toBe(1);
    } finally {
      await browser.dispose();
    }
  });

  test('includeCurrent ends it too', async ({ playwright, request }) => {
    const other = await newUser(playwright, request, adminForMutation());
    const credentials = { username: other.email, password: other.password };
    const browser = await Browser.open(playwright);
    try {
      const token = await webSignIn(browser, credentials);
      const signedOut = await identityApi(request, token, 'POST', '/user-sign-outs', {
        data: { type: 'user-sign-outs', attributes: { userId: other.id, includeCurrent: true } },
      });
      expect(signedOut.status).toBe(201);
      if (edgeChecks()) {
        await refusedAtEdge(request, token);
      }
    } finally {
      await browser.dispose();
    }
  });

  test('an admin signs another user out everywhere', async ({ playwright, request }) => {
    const other = await newUser(playwright, request, adminForMutation());
    const key = new DpopKey();
    const theirs = await nativeSignIn(playwright, key, { username: other.email, password: other.password });
    const browser = await Browser.open(playwright);
    try {
      const adminToken = await webSignIn(browser);
      const signedOut = await identityApi(request, adminToken, 'POST', '/user-sign-outs', {
        data: { type: 'user-sign-outs', attributes: { userId: other.id } },
      });
      expect(signedOut.status).toBe(201);
      expectInvalidGrant(await nativeRefresh(request, theirs.refreshToken, key));
    } finally {
      await browser.dispose();
    }
  });
});
