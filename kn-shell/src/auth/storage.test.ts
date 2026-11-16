import { describe, expect, it } from 'vitest';
import { ISSUER, idToken, MemoryStorage, SLUG } from '../testing/fakes.ts';
import { sessionKey } from './keys.ts';
import { isLive, readSession, type StoredSession, sessionEmail, writeSession } from './storage.ts';

const session: StoredSession = {
  accessToken: 'a',
  idToken: idToken(),
  expiresAt: 2_000,
  refreshExpiresAt: 10_000,
  issuer: ISSUER,
};

describe('the stored session', () => {
  it('one key per workspace', () => {
    const storage = new MemoryStorage();
    writeSession(storage, SLUG, session);
    writeSession(storage, 'other-co', { ...session, accessToken: 'b', issuer: 'https://auth.example.com/other-co' });
    expect(storage.keys().sort()).toEqual([sessionKey('other-co'), sessionKey(SLUG)].sort());
    expect(readSession(storage, SLUG, ISSUER)?.accessToken).toBe('a');
    expect(readSession(storage, 'other-co', 'https://auth.example.com/other-co')?.accessToken).toBe('b');
  });

  it('the stored session holds no refresh token', () => {
    const storage = new MemoryStorage();
    writeSession(storage, SLUG, { ...session, refreshToken: 'secret' } as StoredSession);
    const raw = storage.getItem(sessionKey(SLUG)) ?? '';
    expect(Object.keys(JSON.parse(raw)).sort()).toEqual(
      ['accessToken', 'expiresAt', 'idToken', 'issuer', 'refreshExpiresAt'].sort(),
    );
    expect(raw).not.toContain('secret');
  });

  it('discards a session whose iss differs', () => {
    const storage = new MemoryStorage();
    writeSession(storage, SLUG, { ...session, issuer: 'https://old.example.com/acme-co' });
    expect(readSession(storage, SLUG, ISSUER)).toBeNull();
    expect(storage.getItem(sessionKey(SLUG))).toBeNull();
  });

  it('discards a session that does not parse', () => {
    const storage = new MemoryStorage();
    storage.setItem(sessionKey(SLUG), '{"accessToken":1}');
    expect(readSession(storage, SLUG, ISSUER)).toBeNull();
    expect(storage.getItem(sessionKey(SLUG))).toBeNull();
    storage.setItem(sessionKey(SLUG), 'not json');
    expect(readSession(storage, SLUG, ISSUER)).toBeNull();
  });

  it('is live while the refresh lasts, or else the access token', () => {
    expect(isLive(session, 5_000)).toBe(true);
    expect(isLive(session, 10_000)).toBe(false);
    const { refreshExpiresAt: _, ...noRefresh } = session;
    expect(isLive(noRefresh, 1_999)).toBe(true);
    expect(isLive(noRefresh, 2_000)).toBe(false);
    expect(isLive(null, 0)).toBe(false);
  });

  it("reads the ID token's email for display", () => {
    expect(sessionEmail(session)).toBe('admin@example.com');
    expect(sessionEmail({ ...session, idToken: 'garbage' })).toBeNull();
  });
});
