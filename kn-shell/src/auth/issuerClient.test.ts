import { describe, expect, it } from 'vitest';
import {
  CONFIG,
  discoveryRoute,
  fakeFetch,
  ISSUER,
  idToken,
  json,
  MemoryStorage,
  ORIGIN,
  SLUG,
} from '../testing/fakes.ts';
import { completeCallback } from './callback.ts';
import { createIssuerClient, mayCarryBearer } from './issuerClient.ts';
import { localLocks } from './locks.ts';
import { refreshSession } from './refresh.ts';
import { writeSession } from './storage.ts';
import { saveTransaction } from './transaction.ts';

describe('the issuer client', () => {
  it('Authorization goes only to the password-change and claim-link paths', async () => {
    expect(mayCarryBearer(`${ISSUER}/auth/password/change`, CONFIG, SLUG)).toBe(true);
    expect(mayCarryBearer(`${ISSUER}/claim-links`, CONFIG, SLUG)).toBe(true);
    for (const url of [
      `${ISSUER}/oauth2/token`,
      `${ISSUER}/userinfo`,
      `${ISSUER}/claim-links?x=1`,
      `${ISSUER}/claim-links/extra`,
      'https://auth.example.com/other-co/claim-links',
      `https://evil.example.com/${SLUG}/claim-links`,
      'not a url',
    ]) {
      expect(mayCarryBearer(url, CONFIG, SLUG), url).toBe(false);
    }
    const { fetch, calls } = fakeFetch({
      [`${ISSUER}/auth/password/change`]: () => new Response(null, { status: 204 }),
      [`${ISSUER}/claim-links`]: () =>
        json(201, { data: { type: 'claim-links', id: '1', attributes: { url: 'u', expiresAt: 'e' } } }),
    });
    const client = createIssuerClient(CONFIG, SLUG, { fetch, timeoutMs: () => 1_000, accessToken: () => 'tok' });
    await expect(client.changePassword('old', 'new-password-long')).resolves.toMatchObject({ status: 204 });
    await expect(client.mintClaimLink('user-1')).resolves.toMatchObject({ status: 201 });
    expect(calls.map((c) => c.headers.get('Authorization'))).toEqual(['Bearer tok', 'Bearer tok']);
    expect(calls.map((c) => c.credentials)).toEqual(['omit', 'omit']);
    expect(JSON.parse(calls[0]?.body ?? '{}')).toEqual({
      data: { type: 'password-changes', attributes: { currentPassword: 'old', newPassword: 'new-password-long' } },
    });
    expect(JSON.parse(calls[1]?.body ?? '{}')).toEqual({
      data: { type: 'claim-links', attributes: { userId: 'user-1' } },
    });
  });

  it('credentials are included only on the token and revocation endpoints', async () => {
    const now = Date.now();
    const { fetch, calls } = fakeFetch({
      ...discoveryRoute(),
      [`${ISSUER}/oauth2/token`]: () =>
        json(200, {
          access_token: 'a',
          token_type: 'Bearer',
          expires_in: 60,
          id_token: idToken({ nonce: 'n' }, now),
        }),
    });
    const sessionStorage = new MemoryStorage();
    const localStorage = new MemoryStorage();
    saveTransaction(sessionStorage, {
      slug: SLUG,
      issuer: ISSUER,
      state: 's',
      nonce: 'n',
      verifier: 'v'.repeat(64),
      returnTo: '/x',
    });
    await completeCallback(
      CONFIG,
      SLUG,
      new URL(`${ORIGIN}/${SLUG}/auth/callback?code=c&state=s&iss=${encodeURIComponent(ISSUER)}`),
      {
        fetch,
        timeoutMs: () => 1_000,
        navigation: { assign: () => undefined, replace: () => undefined, replaceUrl: () => undefined },
        localStorage,
        sessionStorage,
        origin: ORIGIN,
        now: () => now,
      },
    );
    writeSession(localStorage, SLUG, {
      accessToken: 'a',
      idToken: 'i',
      expiresAt: 1,
      refreshExpiresAt: now + 60_000,
      issuer: ISSUER,
    });
    await refreshSession(CONFIG, SLUG, 1, {
      fetch,
      timeoutMs: () => 1_000,
      localStorage,
      locks: localLocks(),
      now: () => now,
    });
    const byPath = calls.map((c) => [new URL(c.url).pathname, c.credentials]);
    expect(byPath).toEqual([
      [`/${SLUG}/.well-known/openid-configuration`, 'omit'],
      [`/${SLUG}/oauth2/token`, 'include'],
      [`/${SLUG}/.well-known/openid-configuration`, 'omit'],
      [`/${SLUG}/oauth2/token`, 'include'],
    ]);
    expect(calls.every((c) => !c.headers.has('Authorization'))).toBe(true);
  });

  it('every issuer call has a timeout', async () => {
    const signals: Array<AbortSignal | null | undefined> = [];
    const fetchImpl = (async (_url: string, init: RequestInit) => {
      signals.push(init.signal);
      return new Response(null, { status: 204 });
    }) as unknown as typeof fetch;
    await createIssuerClient(CONFIG, SLUG, {
      fetch: fetchImpl,
      timeoutMs: () => 5,
      accessToken: () => undefined,
    }).changePassword('a', 'b');
    expect(signals[0]).toBeDefined();
  });
});
