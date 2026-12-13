import { beforeEach, describe, expect, it } from 'vitest';
import {
  CONFIG,
  discoveryRoute,
  fakeFetch,
  type Handler,
  ISSUER,
  idToken,
  json,
  MemoryStorage,
  ORIGIN,
  recordingNavigation,
  SLUG,
} from '../testing/fakes.ts';
import { type CallbackDeps, completeCallback } from './callback.ts';
import { CALLBACK_PROCESSED_KEY, justLoggedOutKey, sessionKey, transactionKey } from './keys.ts';
import { resolveReturnPath } from './returnPath.ts';
import { type SignInTransaction, saveTransaction } from './transaction.ts';

// oauth4webapi checks `exp` and `iat` against the real clock.
const NOW = Date.now();
const transaction: SignInTransaction = {
  slug: SLUG,
  issuer: ISSUER,
  state: 'state-123',
  nonce: 'nonce-456',
  verifier: 'v'.repeat(64),
  returnTo: `/${SLUG}/app/o/projects`,
};

let tokenHandler: Handler;
let setup: ReturnType<typeof make>;

function make() {
  const { fetch, calls } = fakeFetch({
    ...discoveryRoute(),
    [`${ISSUER}/oauth2/token`]: (call) => tokenHandler(call),
  });
  const navigation = recordingNavigation();
  const localStorage = new MemoryStorage();
  const sessionStorage = new MemoryStorage();
  const deps: CallbackDeps = {
    fetch,
    timeoutMs: () => 30_000,
    navigation,
    localStorage,
    sessionStorage,
    origin: ORIGIN,
    now: () => NOW,
  };
  saveTransaction(sessionStorage, transaction);
  return { deps, calls, navigation, localStorage, sessionStorage };
}

const tokens = (overrides: Record<string, unknown> = {}) => ({
  access_token: 'access-1',
  token_type: 'Bearer',
  expires_in: 3600,
  refresh_expires_in: 86_400,
  id_token: idToken({ nonce: transaction.nonce }, NOW),
  ...overrides,
});

const callbackUrl = (params: Record<string, string>, slug = SLUG) =>
  new URL(`${ORIGIN}/${slug}/auth/callback?${new URLSearchParams(params).toString()}`);

const good = { code: 'code-1', state: transaction.state, iss: ISSUER };

beforeEach(() => {
  tokenHandler = () => json(200, tokens());
  setup = make();
});

describe('the callback', () => {
  it('stores the session and replaces the URL with the return path', async () => {
    setup.sessionStorage.setItem(justLoggedOutKey(SLUG), 'true');
    const result = await completeCallback(CONFIG, SLUG, callbackUrl(good), setup.deps);
    expect(result).toEqual({ ok: true, returnTo: `/${SLUG}/app/o/projects` });
    const stored = JSON.parse(setup.localStorage.getItem(sessionKey(SLUG)) ?? '{}');
    expect(stored).toEqual({
      accessToken: 'access-1',
      idToken: expect.any(String),
      expiresAt: NOW + 3_600_000,
      refreshExpiresAt: NOW + 86_400_000,
      issuer: ISSUER,
    });
    expect(setup.sessionStorage.getItem(transactionKey(SLUG))).toBeNull();
    // A successful sign-in clears the signed-out flag.
    expect(setup.sessionStorage.getItem(justLoggedOutKey(SLUG))).toBeNull();
  });

  it('the URL is replaced before any boot load', async () => {
    await completeCallback(CONFIG, SLUG, callbackUrl(good), setup.deps);
    expect(setup.navigation.moves).toEqual([['replaceUrl', `/${SLUG}/app/o/projects`]]);
    // Only the issuer was called: discovery and the token endpoint, nothing of the API.
    expect(setup.calls.map((c) => new URL(c.url).pathname)).toEqual([
      `/${SLUG}/.well-known/openid-configuration`,
      `/${SLUG}/oauth2/token`,
    ]);
  });

  it('sends the code with the verifier and includes credentials only on the token endpoint', async () => {
    await completeCallback(CONFIG, SLUG, callbackUrl(good), setup.deps);
    const token = setup.calls.find((c) => c.url === `${ISSUER}/oauth2/token`);
    const body = new URLSearchParams(token?.body);
    expect(body.get('grant_type')).toBe('authorization_code');
    expect(body.get('code')).toBe('code-1');
    expect(body.get('code_verifier')).toBe(transaction.verifier);
    expect(body.get('redirect_uri')).toBe(`${ORIGIN}/${SLUG}/auth/callback`);
    expect(body.get('client_id')).toBe('kelta-platform');
    expect(token?.credentials).toBe('include');
    expect(setup.calls[0]?.credentials).toBe('omit');
  });

  it('a code is exchanged once', async () => {
    const [a, b] = await Promise.all([
      completeCallback(CONFIG, SLUG, callbackUrl(good), setup.deps),
      completeCallback(CONFIG, SLUG, callbackUrl(good), setup.deps),
    ]);
    expect(a).toEqual(b);
    expect(setup.calls.filter((c) => c.url.endsWith('/oauth2/token'))).toHaveLength(1);
    // A reload of the callback URL after the exchange sends nothing again.
    saveTransaction(setup.sessionStorage, transaction);
    expect(setup.sessionStorage.getItem(CALLBACK_PROCESSED_KEY)).toBe(transaction.state);
    const again = await completeCallback(CONFIG, SLUG, callbackUrl(good), setup.deps);
    expect(again).toEqual({ ok: false, code: 'exchange_failed' });
    expect(setup.calls.filter((c) => c.url.endsWith('/oauth2/token'))).toHaveLength(1);
  });

  it('a state mismatch ends on the login page', async () => {
    const result = await completeCallback(CONFIG, SLUG, callbackUrl({ ...good, state: 'other' }), setup.deps);
    expect(result).toEqual({ ok: false, code: 'state_mismatch' });
    expect(setup.navigation.moves).toEqual([['replace', `/${SLUG}/login?error=state_mismatch`]]);
    expect(setup.calls).toEqual([]);
    expect(setup.localStorage.getItem(sessionKey(SLUG))).toBeNull();
  });

  it('an iss parameter other than the tenant issuer is refused', async () => {
    const result = await completeCallback(
      CONFIG,
      SLUG,
      callbackUrl({ ...good, iss: 'https://auth.example.com/other-co' }),
      setup.deps,
    );
    expect(result).toEqual({ ok: false, code: 'iss_mismatch' });
    expect(setup.calls).toEqual([]);
  });

  it('a missing iss parameter is refused', async () => {
    const result = await completeCallback(
      CONFIG,
      SLUG,
      callbackUrl({ code: 'c', state: transaction.state }),
      setup.deps,
    );
    expect(result).toEqual({ ok: false, code: 'iss_mismatch' });
  });

  it("a callback for another workspace's transaction is refused", async () => {
    const result = await completeCallback(CONFIG, 'other-co', callbackUrl(good, 'other-co'), setup.deps);
    expect(result).toEqual({ ok: false, code: 'state_mismatch' });
    expect(setup.navigation.moves).toEqual([['replace', '/other-co/login?error=state_mismatch']]);
    expect(setup.calls).toEqual([]);
  });

  it('a missing transaction is refused', async () => {
    setup.sessionStorage.clear();
    expect(await completeCallback(CONFIG, SLUG, callbackUrl(good), setup.deps)).toEqual({
      ok: false,
      code: 'state_mismatch',
    });
  });

  it('a provider error goes to the login page with its code, never back to the provider', async () => {
    const result = await completeCallback(
      CONFIG,
      SLUG,
      callbackUrl({ error: 'access_denied', error_description: 'nope', state: transaction.state, iss: ISSUER }),
      setup.deps,
    );
    expect(result).toEqual({ ok: false, code: 'access_denied' });
    expect(setup.navigation.moves).toEqual([['replace', `/${SLUG}/login?error=access_denied`]]);
    expect(setup.calls).toEqual([]);
    const odd = await completeCallback(CONFIG, SLUG, callbackUrl({ error: '<script>' }), make().deps);
    expect(odd).toEqual({ ok: false, code: 'unknown' });
  });

  it('no active assignment reaches the login page as its own code (kn-dev spec p9/02 R13)', async () => {
    const answer = { error: 'access_denied', error_description: 'No active assignment', state: transaction.state };
    const result = await completeCallback(CONFIG, SLUG, callbackUrl({ ...answer, iss: ISSUER }), setup.deps);
    expect(result).toEqual({ ok: false, code: 'no_active_assignment' });
    expect(setup.navigation.moves).toEqual([['replace', `/${SLUG}/login?error=no_active_assignment`]]);
  });

  it('an ID token with another iss, aud or nonce is refused', async () => {
    for (const claims of [
      { iss: 'https://auth.example.com/other-co', nonce: transaction.nonce },
      { aud: 'another-client', nonce: transaction.nonce },
      { nonce: 'another-nonce' },
      { nonce: transaction.nonce, exp: Math.floor(NOW / 1000) - 3600 },
    ]) {
      setup = make();
      tokenHandler = () => json(200, tokens({ id_token: idToken(claims, NOW) }));
      const result = await completeCallback(CONFIG, SLUG, callbackUrl(good), setup.deps);
      expect(result, JSON.stringify(claims)).toEqual({ ok: false, code: 'exchange_failed' });
      expect(setup.localStorage.getItem(sessionKey(SLUG))).toBeNull();
    }
  });

  it('a failed exchange goes to the login page', async () => {
    tokenHandler = () => json(400, { error: 'invalid_grant' });
    expect(await completeCallback(CONFIG, SLUG, callbackUrl(good), setup.deps)).toEqual({
      ok: false,
      code: 'exchange_failed',
    });
    expect(setup.navigation.moves).toEqual([['replace', `/${SLUG}/login?error=exchange_failed`]]);
  });

  it('never stores a refresh token from the body', async () => {
    tokenHandler = () => json(200, tokens({ refresh_token: 'should-never-be-stored' }));
    await completeCallback(CONFIG, SLUG, callbackUrl(good), setup.deps);
    expect(setup.localStorage.getItem(sessionKey(SLUG))).not.toContain('should-never-be-stored');
  });
});

describe('the return path', () => {
  it('the return path stays inside the workspace', () => {
    expect(resolveReturnPath(`/${SLUG}/app/o/projects?page=2#top`, ORIGIN, SLUG)).toBe(
      `/${SLUG}/app/o/projects?page=2#top`,
    );
    expect(resolveReturnPath('/other-co/app', ORIGIN, SLUG)).toBe(`/${SLUG}/auth/home`);
    expect(resolveReturnPath(`/${SLUG}`, ORIGIN, SLUG)).toBe(`/${SLUG}/auth/home`);
    expect(resolveReturnPath(null, ORIGIN, SLUG)).toBe(`/${SLUG}/auth/home`);
  });

  it('the return path never points at the login page or the callback', () => {
    for (const path of [
      `/${SLUG}/login`,
      `/${SLUG}/login/`,
      `/${SLUG}/login?error=x`,
      `/${SLUG}/auth/callback?code=1`,
    ]) {
      expect(resolveReturnPath(path, ORIGIN, SLUG)).toBe(`/${SLUG}/auth/home`);
    }
  });

  it('an absolute or protocol-relative return path becomes the app home', () => {
    for (const path of [
      `https://evil.example.com/${SLUG}/app`,
      `//evil.example.com/${SLUG}/app`,
      `/\\evil.example.com/${SLUG}/app`,
      `/${SLUG}/../other-co/app`,
      'javascript:alert(1)',
    ]) {
      expect(resolveReturnPath(path, ORIGIN, SLUG), path).toBe(`/${SLUG}/auth/home`);
    }
  });
});
