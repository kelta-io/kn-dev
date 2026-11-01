/**
 * P1.09b — the revocation endpoint for public clients (spec:
 * kn-dev/specs/p1/09b-identity-sessions.md, §1 "Revocation endpoint", C9, C10, Q6, Q7).
 *
 * Kelta Next suite: runs on Kelta Next only, once 09b lands (P1.09a's test stack until slice 10;
 * the edge checks need slice 10, `edgeChecks()`). Today's Kelta answers `401` to a public client
 * here (spike e §5), so none of this is `@contract`. Status: not yet run.
 * Environment: ../../support.ts.
 */
import { expect, test } from '@playwright/test';
import {
  Browser,
  WAITS_09B,
  cli,
  edgeChecks,
  edgeStatus,
  expectInvalidGrant,
  fakeRefreshToken,
  need,
  oauthError,
  refresh,
  refreshOk,
  refusedAtEdge,
  revoke,
  runsWhen,
  signInWith,
  slicesBuilt,
  spa,
  userinfo,
  type Fetched,
} from '../../support';

test.beforeEach(() => {
  test.skip(!slicesBuilt('09b'), runsWhen('09b'));
});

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

test('a public client must send client_id', async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const browser = await Browser.open(playwright);
  try {
    const tokens = await signInWith(browser, client);
    // §1 step 1: no client, no revocation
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

test('a token of another client is refused and stays valid', async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const browser = await Browser.open(playwright);
  try {
    const tokens = await signInWith(browser, client);
    // Q7: RFC 7009 §2.1, refused with invalid_request; nothing revoked
    for (const token of [tokens.refreshToken as string, tokens.accessToken]) {
      const answer = await revoke(request, { token, client_id: cli().clientId });
      expect(answer.status, answer.text.slice(0, 300)).toBe(400);
      expect(oauthError(answer)).toBe('invalid_request');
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
