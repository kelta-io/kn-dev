import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  currentImpersonation,
  endImpersonation,
  holdImpersonation,
  readOpened,
  startImpersonation,
} from './impersonation.ts';
import type { IssuerAnswer } from './issuerClient.ts';
import { createApiSession } from './session.ts';

const REQUEST = { userId: 'u-1', reason: 'Ticket 4411: the list is empty', mode: 'read-only' } as const;

function answer(status: number, body?: unknown): IssuerAnswer {
  return { status, body, requestId: null };
}

const opened = answer(201, {
  data: { id: 'imp-1', attributes: { expiresAt: '2026-12-16T10:15:00Z' }, meta: { token: 'imp-token' } },
});

describe('starting and ending an impersonation (kn-dev spec p10/14 R39, R44, R50)', () => {
  afterEach(() => holdImpersonation(null));

  it('holds the token in memory and nowhere else', async () => {
    const issuer = { startImpersonation: vi.fn(async () => opened) };
    const outcome = await startImpersonation(issuer, REQUEST, 'Ada');
    expect(outcome.kind).toBe('started');
    expect(currentImpersonation()).toMatchObject({ id: 'imp-1', token: 'imp-token', targetName: 'Ada' });
    for (const store of [window.localStorage, window.sessionStorage]) {
      expect(JSON.stringify({ ...store })).not.toContain('imp-token');
    }
    expect(document.cookie).not.toContain('imp-token');
  });

  it('a stale sign-in asks to sign in again and holds nothing', async () => {
    const issuer = {
      startImpersonation: vi.fn(async () => answer(403, { errors: [{ code: 'REAUTHENTICATION_REQUIRED' }] })),
    };
    expect(await startImpersonation(issuer, REQUEST, 'Ada')).toEqual({ kind: 'reauthenticate' });
    expect(currentImpersonation()).toBeNull();
  });

  it('a refusal carries the server code and holds nothing', async () => {
    const issuer = {
      startImpersonation: vi.fn(async () => answer(409, { errors: [{ code: 'IMPERSONATION_DISABLED' }] })),
    };
    expect(await startImpersonation(issuer, REQUEST, 'Ada')).toEqual({
      kind: 'refused',
      status: 409,
      code: 'IMPERSONATION_DISABLED',
    });
    expect(currentImpersonation()).toBeNull();
  });

  it('an answer without a token is a failure', async () => {
    expect(readOpened(answer(201, { data: { id: 'x', attributes: {} } }), 'Ada')).toBeNull();
    const issuer = { startImpersonation: vi.fn(async () => answer(201, {})) };
    expect(await startImpersonation(issuer, REQUEST, 'Ada')).toEqual({ kind: 'failed' });
  });

  it('ending forgets the token whatever the answer, and deletes the held id', async () => {
    holdImpersonation({ id: 'imp-1', token: 't', expiresAt: new Date(), targetName: 'Ada' });
    const issuer = { endImpersonation: vi.fn(async () => answer(204)) };
    expect(await endImpersonation(issuer)).toBe(true);
    expect(issuer.endImpersonation).toHaveBeenCalledWith('imp-1', undefined);
    expect(currentImpersonation()).toBeNull();
    holdImpersonation({ id: 'imp-2', token: 't', expiresAt: new Date(), targetName: 'Ada' });
    const failing = {
      endImpersonation: vi.fn(async () => {
        throw new Error('network');
      }),
    };
    expect(await endImpersonation(failing)).toBe(false);
    expect(currentImpersonation()).toBeNull();
  });
});

describe('the token swap (kn-dev spec p10/14 R50)', () => {
  afterEach(() => holdImpersonation(null));

  const store = new Map<string, string>();
  const config = { issuerBase: 'https://issuer.example' } as never;
  const deps = {
    localStorage: { getItem: (k: string) => store.get(k) ?? null, removeItem: (k: string) => store.delete(k) } as never,
    sessionStorage: {} as never,
    navigation: { assign: vi.fn(), replace: vi.fn(), replaceUrl: vi.fn() },
    origin: 'https://app.example',
    currentPath: () => '/acme/app',
  } as never;

  it('answers the held token to every call, and drops it on a 401 without ending the person', () => {
    const session = createApiSession(config, 'acme', deps);
    holdImpersonation({ id: 'imp-1', token: 'imp-token', expiresAt: new Date(), targetName: 'Ada' });
    expect(session.accessToken()).toBe('imp-token');
    expect(session.actorAccessToken?.()).toBeUndefined();
    session.unauthorized();
    expect(currentImpersonation()).toBeNull();
    expect((deps as { navigation: { assign: ReturnType<typeof vi.fn> } }).navigation.assign).not.toHaveBeenCalled();
  });

  it('never refreshes an impersonation', async () => {
    const session = createApiSession(config, 'acme', deps);
    holdImpersonation({ id: 'imp-1', token: 'imp-token', expiresAt: new Date(), targetName: 'Ada' });
    await expect(session.refresh()).resolves.toBe(false);
  });
});
