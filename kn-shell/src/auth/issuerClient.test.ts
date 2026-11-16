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
  it('Authorization goes only to the exact explicit issuer command paths', async () => {
    expect(mayCarryBearer(`${ISSUER}/auth/password/change`, CONFIG, SLUG)).toBe(true);
    expect(mayCarryBearer(`${ISSUER}/claim-links`, CONFIG, SLUG)).toBe(true);
    expect(mayCarryBearer(`${ISSUER}/user-invitations`, CONFIG, SLUG)).toBe(true);
    expect(mayCarryBearer(`${ISSUER}/admin-password-resets`, CONFIG, SLUG)).toBe(true);
    for (const url of [
      `${ISSUER}/oauth2/token`,
      `${ISSUER}/userinfo`,
      `${ISSUER}/claim-links?x=1`,
      `${ISSUER}/claim-links/extra`,
      `${ISSUER}/user-invitations/extra`,
      `${ISSUER}/admin-password-resets?tenantId=foreign`,
      'https://auth.example.com/other-co/user-invitations',
      'https://evil.example.com/acme-co/admin-password-resets',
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
      [`${ISSUER}/user-invitations`]: () => json(202, { data: { type: 'user-invitations' } }),
      [`${ISSUER}/admin-password-resets`]: () => json(202, { data: { type: 'admin-password-resets' } }),
    });
    const client = createIssuerClient(CONFIG, SLUG, { fetch, timeoutMs: () => 1_000, accessToken: () => 'tok' });
    await expect(client.changePassword('old', 'new-password-long')).resolves.toMatchObject({ status: 204 });
    await expect(client.mintClaimLink('user-1')).resolves.toMatchObject({ status: 201 });
    await expect(client.inviteUser('user-1')).resolves.toMatchObject({ status: 202 });
    await expect(client.resetUserPassword('user-1')).resolves.toMatchObject({ status: 202 });
    expect(calls.map((c) => c.headers.get('Authorization'))).toEqual(Array(4).fill('Bearer tok'));
    expect(calls.map((c) => c.credentials)).toEqual(Array(4).fill('omit'));
    expect(JSON.parse(calls[0]?.body ?? '{}')).toEqual({
      data: { type: 'password-changes', attributes: { currentPassword: 'old', newPassword: 'new-password-long' } },
    });
    expect(JSON.parse(calls[1]?.body ?? '{}')).toEqual({
      data: { type: 'claim-links', attributes: { userId: 'user-1' } },
    });
    for (const [index, type] of [
      [2, 'user-invitations'],
      [3, 'admin-password-resets'],
    ] as const)
      expect(JSON.parse(calls[index]?.body ?? '{}')).toEqual({ data: { type, attributes: { userId: 'user-1' } } });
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

describe('issuer redirect boundary', () => {
  it('never forwards a command or bearer to a redirected path or origin', async () => {
    const { createServer } = await import('node:http');
    let status = 307;
    let destination = '/auth/acme-co/not-allowlisted';
    let initial = 0;
    let forbidden = 0;
    const other = createServer((_request, response) => {
      forbidden++;
      response.end('{}');
    });
    const server = createServer((request, response) => {
      if (request.url === '/auth/acme-co/user-invitations') {
        initial++;
        response.writeHead(status, { Location: destination });
        response.end();
      } else {
        forbidden++;
        response.end('{}');
      }
    });
    await Promise.all([
      new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve)),
      new Promise<void>((resolve) => other.listen(0, '127.0.0.1', resolve)),
    ]);
    const address = server.address();
    const foreign = other.address();
    if (!address || typeof address === 'string' || !foreign || typeof foreign === 'string')
      throw new Error('loopback listener missing');
    try {
      const client = createIssuerClient({ ...CONFIG, issuerBase: `http://127.0.0.1:${address.port}/auth` }, SLUG, {
        fetch: globalThis.fetch,
        timeoutMs: () => 1000,
        accessToken: () => 'synthetic-test-token',
      });
      for (const target of ['/auth/acme-co/not-allowlisted', `http://127.0.0.1:${foreign.port}/elsewhere`]) {
        destination = target;
        for (const code of [301, 302, 303, 307, 308]) {
          status = code;
          await expect(client.inviteUser('synthetic-user')).rejects.toThrow();
        }
      }
      expect(initial).toBe(10);
      expect(forbidden).toBe(0);
    } finally {
      for (const listener of [server, other]) listener.closeAllConnections();
      await Promise.all(
        [server, other].map(
          (listener) =>
            new Promise<void>((resolve, reject) => listener.close((error) => (error ? reject(error) : resolve()))),
        ),
      );
    }
  });
});
