import { describe, expect, it } from 'vitest';
import { writeSession } from '../auth/storage.ts';
import { ISSUER, MemoryStorage } from '../testing/fakes.ts';
import {
  forgetWorkspace,
  isSignedIn,
  listWorkspaces,
  MAX_USERS,
  MAX_WORKSPACES,
  RECENT_TENANTS_KEY,
  rememberWorkspace,
} from './recent.ts';

const NOW = 1_800_000_000_000;
const user = (n: number) => ({ email: `user${n}@example.com`, name: `User ${n}` });
const slug = (n: number) => `workspace-${n}`;

describe('remembered workspaces', () => {
  it('at most 8 workspaces and 5 users, no tokens', () => {
    const storage = new MemoryStorage();
    for (let n = 0; n < 10; n += 1) {
      rememberWorkspace(storage, { slug: slug(n), name: `W${n}`, user: user(n), now: NOW + n });
    }
    for (let n = 0; n < 7; n += 1) {
      rememberWorkspace(storage, { slug: slug(9), name: 'W9', user: user(n), now: NOW + 100 + n });
    }
    const workspaces = listWorkspaces(storage);
    expect(workspaces).toHaveLength(MAX_WORKSPACES);
    expect(workspaces.map((w) => w.slug)).toEqual([9, 8, 7, 6, 5, 4, 3, 2].map(slug));
    expect(workspaces[0]?.users).toHaveLength(MAX_USERS);
    expect(workspaces[0]?.users[0]).toEqual(user(6));
    // A planted token never survives a rewrite.
    const raw = JSON.parse(storage.getItem(RECENT_TENANTS_KEY) ?? '[]') as Array<Record<string, unknown>>;
    raw[0] = { ...raw[0], accessToken: 'leaked' };
    storage.setItem(RECENT_TENANTS_KEY, JSON.stringify(raw));
    rememberWorkspace(storage, { slug: slug(8), name: 'W8', user: null, now: NOW + 200 });
    const stored = storage.getItem(RECENT_TENANTS_KEY) ?? '';
    expect(stored).not.toContain('leaked');
    expect(stored).not.toMatch(/token/i);
  });

  it('Signed in reads refreshExpiresAt or an unexpired access token', () => {
    const storage = new MemoryStorage();
    const base = { accessToken: 'a', idToken: 'i', issuer: ISSUER };
    expect(isSignedIn(storage, slug(1), NOW)).toBe(false);
    writeSession(storage, slug(1), { ...base, expiresAt: NOW - 1, refreshExpiresAt: NOW + 1 });
    expect(isSignedIn(storage, slug(1), NOW)).toBe(true);
    writeSession(storage, slug(2), { ...base, expiresAt: NOW + 1 });
    expect(isSignedIn(storage, slug(2), NOW)).toBe(true);
    writeSession(storage, slug(3), { ...base, expiresAt: NOW - 1, refreshExpiresAt: NOW - 1 });
    expect(isSignedIn(storage, slug(3), NOW)).toBe(false);
    writeSession(storage, slug(4), { ...base, expiresAt: NOW - 1 });
    expect(isSignedIn(storage, slug(4), NOW)).toBe(false);
  });

  it('Forget removes the workspace and its users', () => {
    const storage = new MemoryStorage();
    rememberWorkspace(storage, { slug: slug(1), name: 'W1', user: user(1), now: NOW });
    rememberWorkspace(storage, { slug: slug(2), name: 'W2', user: user(2), now: NOW + 1 });
    forgetWorkspace(storage, slug(2));
    expect(listWorkspaces(storage).map((w) => w.slug)).toEqual([slug(1)]);
    expect(storage.getItem(RECENT_TENANTS_KEY)).not.toContain('user2@example.com');
    forgetWorkspace(storage, slug(1));
    expect(storage.getItem(RECENT_TENANTS_KEY)).toBeNull();
  });

  it('no slug is special', () => {
    const storage = new MemoryStorage();
    for (const s of ['default', 'platform', 'admin', 'system']) {
      rememberWorkspace(storage, { slug: s, name: s, user: user(1), now: NOW });
      expect(listWorkspaces(storage).find((w) => w.slug === s)).toMatchObject({ slug: s, name: s });
      forgetWorkspace(storage, s);
      expect(listWorkspaces(storage)).toEqual([]);
    }
  });

  it('drops malformed entries', () => {
    const storage = new MemoryStorage();
    storage.setItem(RECENT_TENANTS_KEY, JSON.stringify([{ slug: 'Bad Slug', name: 'x' }, { slug: slug(1) }, 'x']));
    expect(listWorkspaces(storage)).toEqual([]);
    storage.setItem(RECENT_TENANTS_KEY, '{not json');
    expect(listWorkspaces(storage)).toEqual([]);
  });
});
