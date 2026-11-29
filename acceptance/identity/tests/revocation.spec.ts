/**
 * P1.09b — the revocation endpoint for public clients (spec:
 * kn-dev/specs/p1/09b-identity-sessions.md, §1 "Revocation endpoint", C9, C10, Q6, Q7).
 *
 * Kelta Next suite: runs on Kelta Next only, once 09b lands (on kn-dev's test stack;
 * the edge checks need slice 10, `edgeChecks()`). Today's Kelta answers `401` to a public client
 * here (spike e §5). (review 2026-11-01, finding 8) The one answer both shared, `401` without
 * client authentication, was kn-acceptance's `@contract` case "the revocation endpoint refuses a
 * caller without client authentication"; `a refused revocation ends nothing` checks it here, with
 * Kelta Next's `invalid_client` code (kn-dev spec ops/acceptance-in-kn-dev §4).
 * Environment: ../support/sessions.ts.
 */
import { expect, test } from '@playwright/test';
import {
  Browser,
  WAITS_09B,
  cli,
  codeFlow,
  edgeChecks,
  edgeStatus,
  expectInvalidGrant,
  fakeRefreshToken,
  gateOnIdentitySlices,
  need,
  oauthError,
  refresh,
  refreshOk,
  refusedAtEdge,
  revoke,
  signInWith,
  spa,
  userinfo,
  type Fetched,
} from '../support/sessions';
import { forSlice } from '../support/slices';
import { DpopKey, NATIVE_APP_SCHEME, NATIVE_CLIENT_ID, WAITS_P8, nativeRedeem, nativeRedirect, nativeRefresh, nextRefresh } from '../support/native';

// 09b on top of 09a; 10 is not in the gate (09a review 2026-11-01, finding 11): `edgeChecks()`
gateOnIdentitySlices('09b');

/** RFC 7009 §2.2: `200` with an empty body, whether or not anything was revoked. */
function expectRevoked(answer: Fetched): void {
  expect(answer.status, answer.text.slice(0, 300)).toBe(200);
  expect(answer.text).toBe('');
  expect(answer.headers['cache-control'] ?? '').toContain('no-store');
}

test('revoking a refresh token ends its grant', async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const browser = await Browser.open(playwright);
  try {
    const first = await signInWith(browser, client);
    const second = await refreshOk(request, client.clientId, first.refreshToken as string);
    expectRevoked(await revoke(request, { token: second.refreshToken, client_id: client.clientId }));
    // C9, Q6: the refresh token and every access token of the grant end
    expectInvalidGrant(await refresh(request, client.clientId, second.refreshToken));
    expect((await userinfo(request, second.accessToken)).status).toBe(401);
    expect((await userinfo(request, first.accessToken)).status).toBe(401);
    if (edgeChecks()) {
      // C10: the edge within the bound
      const took = await refusedAtEdge(request, second.accessToken);
      test.info().annotations.push({ type: 'revocation-ms', description: String(took) });
    }
    // Revoking it again changes nothing and still answers 200
    expectRevoked(await revoke(request, { token: second.refreshToken, client_id: client.clientId }));
  } finally {
    await browser.dispose();
  }
});

test('revoking an access token ends its grant', async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const browser = await Browser.open(playwright);
  try {
    const tokens = await signInWith(browser, client);
    // Q6: the hint is ignored; the access token's grant ends, its refresh token too
    expectRevoked(await revoke(request, { token: tokens.accessToken, token_type_hint: 'refresh_token', client_id: client.clientId }));
    expect((await userinfo(request, tokens.accessToken)).status).toBe(401);
    expectInvalidGrant(await refresh(request, client.clientId, tokens.refreshToken as string));
    if (edgeChecks()) {
      await refusedAtEdge(request, tokens.accessToken);
    }
  } finally {
    await browser.dispose();
  }
  // The CLI, which has no refresh token, ends its own grant the same way
  const terminal = await Browser.open(playwright);
  try {
    const tokens = await signInWith(terminal, cli());
    expectRevoked(await revoke(request, { token: tokens.accessToken, client_id: cli().clientId }));
    expect((await userinfo(request, tokens.accessToken)).status).toBe(401);
  } finally {
    await terminal.dispose();
  }
});

test('an unknown or malformed token answers 200', async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const browser = await Browser.open(playwright);
  try {
    const tokens = await signInWith(browser, client);
    // RFC 7009 §2.2: nothing to revoke is not an error
    expectRevoked(await revoke(request, { token: fakeRefreshToken(), client_id: client.clientId }));
    expectRevoked(await revoke(request, { token: 'a.b.c', client_id: client.clientId }));
    // An ID token is not a revocable token: 200, and nothing ends
    expectRevoked(await revoke(request, { token: tokens.idToken, client_id: client.clientId }));
    expect((await userinfo(request, tokens.accessToken)).status).toBe(200);
    // ...but a missing token is a malformed request
    const missing = await revoke(request, { client_id: client.clientId });
    expect(missing.status, missing.text.slice(0, 300)).toBe(400);
    expect(oauthError(missing)).toBe('invalid_request');
    await refreshOk(request, client.clientId, tokens.refreshToken as string);
  } finally {
    await browser.dispose();
  }
});

test('a refused revocation ends nothing', async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const browser = await Browser.open(playwright);
  try {
    const tokens = await signInWith(browser, client);
    // §1 step 1: no client or an unknown client, no revocation
    const anonymous = await revoke(request, { token: tokens.refreshToken as string });
    expect(anonymous.status, anonymous.text.slice(0, 300)).toBe(401);
    expect(oauthError(anonymous)).toBe('invalid_client');
    const unknown = await revoke(request, { token: tokens.refreshToken as string, client_id: `unknown-${fakeRefreshToken().slice(0, 8)}` });
    expect(unknown.status, unknown.text.slice(0, 300)).toBe(401);
    expect(oauthError(unknown)).toBe('invalid_client');
    // Neither ended the grant
    await refreshOk(request, client.clientId, tokens.refreshToken as string);
  } finally {
    await browser.dispose();
  }
});

test("a public client cannot revoke or probe another client's token", async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const browser = await Browser.open(playwright);
  try {
    const tokens = await signInWith(browser, client);
    // (review 2026-11-01, finding 11) Q7: a public caller gets the answer of an unknown token,
    // 200 with an empty body, so it learns nothing about the family; nothing is revoked
    for (const token of [tokens.refreshToken as string, tokens.accessToken]) {
      expectRevoked(await revoke(request, { token, client_id: cli().clientId }));
    }
    expect((await userinfo(request, tokens.accessToken)).status).toBe(200);
    if (edgeChecks()) {
      expect(await edgeStatus(request, tokens.accessToken)).toBe(200);
    }
    await refreshOk(request, client.clientId, tokens.refreshToken as string);
  } finally {
    await browser.dispose();
  }
});

test('revoking a rotated refresh token ends the live family', async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const browser = await Browser.open(playwright);
  try {
    const first = await signInWith(browser, client);
    const second = await refreshOk(request, client.clientId, first.refreshToken as string);
    // (review 2026-11-01, finding 9) C9: the rotated token still names its grant, so revoking it
    // ends the whole family, the newer refresh token and access token included
    expectRevoked(await revoke(request, { token: first.refreshToken as string, client_id: client.clientId }));
    expectInvalidGrant(await refresh(request, client.clientId, second.refreshToken));
    expect((await userinfo(request, second.accessToken)).status).toBe(401);
    if (edgeChecks()) {
      await refusedAtEdge(request, second.accessToken);
    }
  } finally {
    await browser.dispose();
  }
});

test.describe('P8.03 native revocation', forSlice('p8/03'), () => {
  test('the native client revokes its family without a proof', async ({ playwright, request }) => {
    const scheme = need(NATIVE_APP_SCHEME, WAITS_P8.scheme);
    const key = new DpopKey();
    const browser = await Browser.open(playwright);
    try {
      const flow = await codeFlow(browser, { clientId: NATIVE_CLIENT_ID, redirectUri: nativeRedirect(scheme), extra: [['dpop_jkt', key.jkt]] });
      const token = nextRefresh(await nativeRedeem(browser.request, flow.code, flow.verifier, flow.params.redirectUri, key));
      // R13: RFC 7009 needs no proof; whoever holds the token may end it.
      expectRevoked(await revoke(request, { token, client_id: NATIVE_CLIENT_ID }));
      expectInvalidGrant(await nativeRefresh(request, token, key));
    } finally {
      await browser.dispose();
    }
  });
});
