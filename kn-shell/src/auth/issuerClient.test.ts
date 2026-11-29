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
    expect(mayCarryBearer(`${ISSUER}/account-unlocks`, CONFIG, SLUG)).toBe(true);
    expect(mayCarryBearer(`${ISSUER}/email-verifications`, CONFIG, SLUG)).toBe(true);
    for (const url of [
      `${ISSUER}/oauth2/token`,
      `${ISSUER}/userinfo`,
      `${ISSUER}/claim-links?x=1`,
      `${ISSUER}/claim-links/extra`,
      `${ISSUER}/user-invitations/extra`,
      `${ISSUER}/admin-password-resets?tenantId=foreign`,
      `${ISSUER}/account-unlocks/extra`,
      `${ISSUER}/email-verifications/extra`,
      `${ISSUER}/email-verifications?userId=x`,
      'https://evil.example.com/acme-co/email-verifications',
      'https://evil.example.com/acme-co/account-unlocks',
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
      [`${ISSUER}/account-unlocks`]: () => json(201, { data: { type: 'account-unlocks' } }),
      [`${ISSUER}/email-verifications`]: () => json(202, { data: { type: 'email-verifications' } }),
    });
    const client = createIssuerClient(CONFIG, SLUG, { fetch, timeoutMs: () => 1_000, accessToken: () => 'tok' });
    await expect(client.changePassword('old', 'new-password-long')).resolves.toMatchObject({ status: 204 });
    await expect(client.mintClaimLink('user-1')).resolves.toMatchObject({ status: 201 });
    await expect(client.inviteUser('user-1')).resolves.toMatchObject({ status: 202 });
    await expect(client.resetUserPassword('user-1')).resolves.toMatchObject({ status: 202 });
    await expect(client.unlockUser('user-1')).resolves.toMatchObject({ status: 201 });
    await expect(client.requestEmailVerification('user-1')).resolves.toMatchObject({ status: 202 });
    expect(calls.map((c) => c.headers.get('Authorization'))).toEqual(Array(6).fill('Bearer tok'));
    expect(calls.map((c) => c.credentials)).toEqual(Array(6).fill('omit'));
    expect(JSON.parse(calls[0]?.body ?? '{}')).toEqual({
      data: { type: 'password-changes', attributes: { currentPassword: 'old', newPassword: 'new-password-long' } },
    });
    expect(JSON.parse(calls[1]?.body ?? '{}')).toEqual({
      data: { type: 'claim-links', attributes: { userId: 'user-1' } },
    });
    for (const [index, type] of [
      [2, 'user-invitations'],
      [3, 'admin-password-resets'],
      [4, 'account-unlocks'],
      [5, 'email-verifications'],
    ] as const)
      expect(JSON.parse(calls[index]?.body ?? '{}')).toEqual({ data: { type, attributes: { userId: 'user-1' } } });
  });

  it('the connected-app commands carry Authorization only on their resource paths (spec p5/08)', async () => {
    for (const url of [
      `${ISSUER}/connected-app-secrets`,
      `${ISSUER}/connected-app-secrets?filter%5BconnectedApp%5D=app-1`,
      `${ISSUER}/connected-app-secrets/0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a`,
      `${ISSUER}/connected-app-grants?filter%5BconnectedApp%5D=app-1&filter%5Bactive%5D=true&page%5Bafter%5D=c1`,
      `${ISSUER}/connected-app-grants/g-1`,
    ]) {
      expect(mayCarryBearer(url, CONFIG, SLUG), url).toBe(true);
    }
    for (const url of [
      `${ISSUER}/connected-app-secrets?tenantId=foreign`,
      `${ISSUER}/connected-app-secrets/s-1?x=1`,
      `${ISSUER}/connected-app-secrets/s-1/extra`,
      `${ISSUER}/connected-app-secrets/`,
      `${ISSUER}/connected-app-secrets/a%2Fb`,
      `${ISSUER}/connected-app-grantsx`,
      'https://auth.example.com/other-co/connected-app-grants/g-1',
      `https://evil.example.com/${SLUG}/connected-app-secrets`,
    ]) {
      expect(mayCarryBearer(url, CONFIG, SLUG), url).toBe(false);
    }
    const { fetch, calls } = fakeFetch({
      [`${ISSUER}/connected-app-secrets`]: (call) =>
        call.method === 'POST'
          ? json(201, { data: { type: 'connected-app-secrets', id: 's1' } })
          : json(200, { data: [] }),
      [`${ISSUER}/connected-app-secrets/s1`]: () => new Response(null, { status: 204 }),
      [`${ISSUER}/connected-app-grants`]: () => json(200, { data: [] }),
      [`${ISSUER}/connected-app-grants/g1`]: () => new Response(null, { status: 204 }),
    });
    const client = createIssuerClient(CONFIG, SLUG, { fetch, timeoutMs: () => 1_000, accessToken: () => 'tok' });
    await expect(client.listConnectedAppSecrets('app-1')).resolves.toMatchObject({ status: 200 });
    await expect(client.mintConnectedAppSecret('app-1', '2027-01-01T00:00:00Z')).resolves.toMatchObject({
      status: 201,
    });
    await expect(client.mintConnectedAppSecret('app-1', null)).resolves.toMatchObject({ status: 201 });
    await expect(client.deleteConnectedAppSecret('s1')).resolves.toMatchObject({ status: 204 });
    await expect(client.listConnectedAppGrants('app-1', { active: true, after: 'c1' })).resolves.toMatchObject({
      status: 200,
    });
    await expect(client.listConnectedAppGrants('app-1', { active: false })).resolves.toMatchObject({ status: 200 });
    await expect(client.revokeConnectedAppGrant('g1')).resolves.toMatchObject({ status: 204 });
    expect(calls.map((c) => [c.method, c.url.replace(ISSUER, '')])).toEqual([
      ['GET', '/connected-app-secrets?filter%5BconnectedApp%5D=app-1'],
      ['POST', '/connected-app-secrets'],
      ['POST', '/connected-app-secrets'],
      ['DELETE', '/connected-app-secrets/s1'],
      ['GET', '/connected-app-grants?filter%5BconnectedApp%5D=app-1&filter%5Bactive%5D=true&page%5Bafter%5D=c1'],
      ['GET', '/connected-app-grants?filter%5BconnectedApp%5D=app-1'],
      ['DELETE', '/connected-app-grants/g1'],
    ]);
    expect(calls.map((c) => c.headers.get('Authorization'))).toEqual(Array(7).fill('Bearer tok'));
    expect(calls.map((c) => c.credentials)).toEqual(Array(7).fill('omit'));
    expect(calls.map((c) => c.headers.has('Content-Type'))).toEqual([false, true, true, false, false, false, false]);
    expect(JSON.parse(calls[1]?.body ?? '{}')).toEqual({
      data: {
        type: 'connected-app-secrets',
        attributes: { expiresAt: '2027-01-01T00:00:00Z' },
        relationships: { connectedApp: { data: { type: 'connected-apps', id: 'app-1' } } },
      },
    });
    expect(JSON.parse(calls[2]?.body ?? '{}').data.attributes).toEqual({});
  });

  it('the MFA commands carry Authorization only on the mfa-factors paths (kn-dev spec p5/05 C11)', async () => {
    const ID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a';
    for (const url of [`${ISSUER}/mfa-factors?filter%5Buser%5D=${ID}`, `${ISSUER}/mfa-factors/${ID}`]) {
      expect(mayCarryBearer(url, CONFIG, SLUG), url).toBe(true);
    }
    for (const url of [
      `${ISSUER}/mfa-factors?filter%5BconnectedApp%5D=app-1`,
      `${ISSUER}/connected-app-secrets?filter%5Buser%5D=${ID}`,
      `${ISSUER}/mfa-factors/${ID}?x=1`,
      `${ISSUER}/mfa-factors/${ID}/extra`,
      `${ISSUER}/mfa-factorsx`,
      `https://evil.example.com/${SLUG}/mfa-factors`,
    ]) {
      expect(mayCarryBearer(url, CONFIG, SLUG), url).toBe(false);
    }
    const { fetch, calls } = fakeFetch({
      [`${ISSUER}/mfa-factors`]: () => json(200, { data: [] }),
      [`${ISSUER}/mfa-factors/f1`]: () => new Response(null, { status: 204 }),
    });
    const client = createIssuerClient(CONFIG, SLUG, { fetch, timeoutMs: () => 1_000, accessToken: () => 'tok' });
    await expect(client.listMfaFactors(ID)).resolves.toMatchObject({ status: 200 });
    await expect(client.resetMfaFactor('f1')).resolves.toMatchObject({ status: 204 });
    expect(calls.map((c) => [c.method, c.url.replace(ISSUER, '')])).toEqual([
      ['GET', `/mfa-factors?filter%5Buser%5D=${ID}`],
      ['DELETE', '/mfa-factors/f1'],
    ]);
    expect(calls.map((c) => c.headers.get('Authorization'))).toEqual(['Bearer tok', 'Bearer tok']);
    expect(calls.map((c) => c.credentials)).toEqual(['omit', 'omit']);
  });

  it('the consent commands carry Authorization only on the app-consents paths (kn-dev spec p5/09 C11, C12)', async () => {
    const ID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a';
    for (const url of [
      `${ISSUER}/app-consents`,
      `${ISSUER}/app-consents?page%5Bafter%5D=1.x`,
      `${ISSUER}/app-consents/${ID}`,
    ]) {
      expect(mayCarryBearer(url, CONFIG, SLUG), url).toBe(true);
    }
    for (const url of [
      `${ISSUER}/app-consents?filter%5Buser%5D=${ID}`,
      `${ISSUER}/app-consents?include=connectedApp`,
      `${ISSUER}/app-consents/${ID}?x=1`,
      `${ISSUER}/app-consents/${ID}/extra`,
      `https://evil.example.com/${SLUG}/app-consents`,
    ]) {
      expect(mayCarryBearer(url, CONFIG, SLUG), url).toBe(false);
    }
    const { fetch, calls } = fakeFetch({
      [`${ISSUER}/app-consents`]: () => json(200, { data: [] }),
      [`${ISSUER}/app-consents/c1`]: () => new Response(null, { status: 204 }),
    });
    const client = createIssuerClient(CONFIG, SLUG, { fetch, timeoutMs: () => 1_000, accessToken: () => 'tok' });
    await expect(client.listAppConsents(undefined)).resolves.toMatchObject({ status: 200 });
    await expect(client.listAppConsents('1.x')).resolves.toMatchObject({ status: 200 });
    await expect(client.withdrawAppConsent('c1')).resolves.toMatchObject({ status: 204 });
    expect(calls.map((c) => [c.method, c.url.replace(ISSUER, '')])).toEqual([
      ['GET', '/app-consents'],
      ['GET', '/app-consents?page%5Bafter%5D=1.x'],
      ['DELETE', '/app-consents/c1'],
    ]);
    expect(calls.map((c) => c.headers.get('Authorization'))).toEqual(['Bearer tok', 'Bearer tok', 'Bearer tok']);
  });

  it('the device-session commands carry Authorization only on their paths (kn-dev spec p8/03 R17, R21–R23)', async () => {
    const ID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a';
    for (const url of [
      `${ISSUER}/device-sessions`,
      `${ISSUER}/device-sessions?filter%5Buser%5D=${ID}&page%5Bafter%5D=1.x`,
      `${ISSUER}/device-sessions/${ID}`,
      `${ISSUER}/user-sign-outs`,
      `${ISSUER}/device-approvals`,
    ]) {
      expect(mayCarryBearer(url, CONFIG, SLUG), url).toBe(true);
    }
    for (const url of [
      `${ISSUER}/device-sessions?include=user`,
      `${ISSUER}/device-sessions/${ID}?x=1`,
      `${ISSUER}/device-sessions/${ID}/extra`,
      `${ISSUER}/user-sign-outs?x=1`,
      `${ISSUER}/oauth2/device_authorization`,
      `https://evil.example.com/${SLUG}/device-sessions`,
    ]) {
      expect(mayCarryBearer(url, CONFIG, SLUG), url).toBe(false);
    }
    const { fetch, calls } = fakeFetch({
      [`${ISSUER}/device-sessions`]: () => json(200, { data: [] }),
      [`${ISSUER}/device-sessions/g1`]: () => new Response(null, { status: 204 }),
      [`${ISSUER}/user-sign-outs`]: () => json(201, { data: { type: 'user-sign-outs', id: 'x' } }),
      [`${ISSUER}/device-approvals`]: () => json(201, { data: { type: 'device-approvals', id: 'y' } }),
    });
    const client = createIssuerClient(CONFIG, SLUG, { fetch, timeoutMs: () => 1_000, accessToken: () => 'tok' });
    await expect(client.listDeviceSessions(undefined, undefined)).resolves.toMatchObject({ status: 200 });
    await expect(client.listDeviceSessions(ID, '1.x')).resolves.toMatchObject({ status: 200 });
    await expect(client.deleteDeviceSession('g1')).resolves.toMatchObject({ status: 204 });
    await expect(client.signOutEverywhere(ID, false)).resolves.toMatchObject({ status: 201 });
    await expect(client.decideDevice('BCDF-GHJK', 'approve')).resolves.toMatchObject({ status: 201 });
    expect(calls.map((c) => [c.method, c.url.replace(ISSUER, '')])).toEqual([
      ['GET', '/device-sessions'],
      ['GET', `/device-sessions?filter%5Buser%5D=${ID}&page%5Bafter%5D=1.x`],
      ['DELETE', '/device-sessions/g1'],
      ['POST', '/user-sign-outs'],
      ['POST', '/device-approvals'],
    ]);
    expect(calls.every((c) => c.headers.get('Authorization') === 'Bearer tok')).toBe(true);
    expect(calls.map((c) => c.credentials)).toEqual(['omit', 'omit', 'omit', 'omit', 'omit']);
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
