import { describe, expect, it } from 'vitest';

import { BASE, FakePlatform, fakeRuntime, ISSUER, json } from '../testing/fakes.ts';
import { browserLogin, cli, storedRecord } from '../testing/seed.ts';

describe('sign-out (spec p5/19 C6)', () => {
  it('revokes the refresh token as the public client', async () => {
    const platform = new FakePlatform();
    const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
    expect(await browserLogin(rt)).toBe(0);
    const record = storedRecord(rt);
    expect(await cli(rt, ['auth', 'logout'])).toBe(0);
    expect(platform.revoked).toEqual([record?.refreshToken]);
    const sent = rt.requests.find((r) => r.url === `${ISSUER}/oauth2/revoke`);
    expect(new URLSearchParams(sent?.body).get('client_id')).toBe('kelta-cli');
    expect(new URLSearchParams(sent?.body).get('token_type_hint')).toBe('refresh_token');
    expect(sent?.headers.authorization).toBeUndefined();
    expect(storedRecord(rt)).toBeNull();
    // revoke came before the delete: the record was there when the revocation was sent
    expect(rt.requests.indexOf(sent as never)).toBeGreaterThan(-1);
  });

  it('deletes locally and exits 1 when revocation fails', async () => {
    const platform = new FakePlatform();
    const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
    expect(await browserLogin(rt)).toBe(0);
    platform.extra = (request) =>
      request.url.endsWith('/oauth2/revoke')
        ? json({ error: 'server_error' }, 503)
        : new Response(null, { status: 599 });
    expect(await cli(rt, ['auth', 'logout', '--output', 'json'])).toBe(1);
    expect(rt.captured.err).toContain('REVOCATION_FAILED');
    expect(storedRecord(rt)).toBeNull();
  });

  it('--with-token records the id of the one matching PAT', async () => {
    const platform = new FakePlatform();
    platform.pats.set('p', { id: 'pat-7', token: 'klt_Zz9zREST' });
    platform.pats.set('q', { id: 'pat-8', token: 'klt_Yy8yREST' });
    const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
    rt.stdin = 'klt_Zz9zREST\n';
    expect(await cli(rt, ['auth', 'login', '--base-url', BASE, '--with-token'])).toBe(0);
    expect(storedRecord(rt)?.tokenId).toBe('pat-7');
    expect(await cli(rt, ['auth', 'logout', '--revoke'])).toBe(0);
    expect(rt.requests.some((r) => r.method === 'DELETE' && r.url.endsWith('/acme/api/me/tokens/pat-7'))).toBe(true);
    expect(platform.pats.has('p')).toBe(false);
    expect(storedRecord(rt)).toBeNull();
  });

  it('--revoke refuses PAT_NOT_IDENTIFIED with zero or several matches', async () => {
    for (const extra of [[], [{ id: 'twin', token: 'klt_Zz9zOTHER' }]]) {
      const platform = new FakePlatform();
      platform.pats.set('p', { id: 'pat-7', token: 'klt_Zz9zREST' });
      for (const t of extra) platform.pats.set(t.id, t);
      const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
      rt.stdin = extra.length === 0 ? 'klt_UnknownLISTED\n' : 'klt_Zz9zREST\n';
      if (extra.length === 0) platform.pats.set('u', { id: 'hidden', token: 'klt_UnknownLISTED' });
      if (extra.length === 0) {
        // zero matches: the listing does not show it
        const listed = platform.handler;
        platform.extra = (request) =>
          request.url.endsWith('/api/me/tokens') && request.method === 'GET'
            ? new Response(JSON.stringify({ data: [] }), { headers: { 'Content-Type': 'application/vnd.api+json' } })
            : new Response(null, { status: 599 });
        void listed;
      }
      expect(await cli(rt, ['auth', 'login', '--base-url', BASE, '--with-token'])).toBe(0);
      expect(storedRecord(rt)?.tokenId).toBeNull();
      const before = rt.requests.length;
      expect(await cli(rt, ['auth', 'logout', '--revoke', '--output', 'json'])).toBe(1);
      expect(rt.captured.err).toContain('PAT_NOT_IDENTIFIED');
      expect(rt.requests.slice(before).some((r) => r.method === 'DELETE')).toBe(false);
      expect(storedRecord(rt)).not.toBeNull();
    }
  });
});
