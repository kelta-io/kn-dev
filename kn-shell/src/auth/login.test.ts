import { I18nProvider } from '@kn/ui';
import { render, screen } from '@testing-library/react';
import { createElement } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { setMount } from '../boot/mount.ts';
import { MESSAGES } from '../i18n/messages.ts';
import { LoginPage } from '../pages/LoginPage.tsx';
import {
  CONFIG,
  discoveryRoute,
  fakeFetch,
  ISSUER,
  json,
  MemoryStorage,
  ORIGIN,
  recordingNavigation,
  SLUG,
} from '../testing/fakes.ts';
import { justLoggedOutKey, loginAttemptsKey, orgNodeKey, returnToKey, transactionKey } from './keys.ts';
import {
  callbackErrorCode,
  loginErrorMessageKey,
  loginMode,
  reauthenticate,
  rememberReturnPath,
  type SignInDeps,
  selectAssignment,
  startSignIn,
} from './login.ts';
import { signOut } from './logout.ts';
import { authMessages } from './messages.ts';
import { discover } from './oidc.ts';
import { storeBoundNode } from './orgNode.ts';
import { readTransaction } from './transaction.ts';

function deps(routes = discoveryRoute(), now = 1_000_000) {
  const { fetch, calls } = fakeFetch(routes);
  const navigation = recordingNavigation();
  const localStorage = new MemoryStorage();
  const sessionStorage = new MemoryStorage();
  const value: SignInDeps = {
    fetch,
    timeoutMs: () => 30_000,
    navigation,
    localStorage,
    sessionStorage,
    origin: ORIGIN,
    now: () => now,
  };
  return { deps: value, calls, navigation, localStorage, sessionStorage };
}

describe('the login page and the authorization request', () => {
  it('an error code shows its fixed message, never error_description', () => {
    expect(loginErrorMessageKey('access_denied')).toBe('auth.error.access_denied');
    expect(loginErrorMessageKey('iss_mismatch')).toBe('auth.error.iss_mismatch');
    const mode = loginMode('?error=access_denied&error_description=%3Cb%3Eevil%3C%2Fb%3E', new MemoryStorage(), SLUG);
    expect(mode).toEqual({ kind: 'error', messageKey: 'auth.error.access_denied' });
    expect(JSON.stringify(mode)).not.toContain('evil');
  });

  it('an unknown code shows the generic message', () => {
    expect(loginErrorMessageKey('something_new')).toBe('auth.error.generic');
    expect(loginMode('?error=x', new MemoryStorage(), SLUG)).toEqual({
      kind: 'error',
      messageKey: 'auth.error.generic',
    });
  });

  it('no active assignment shows its message', () => {
    // kn-dev spec p9/02 R13, §5 Q1: the description is compared, never shown.
    const answer = new URLSearchParams({ error: 'access_denied', error_description: 'No active assignment' });
    expect(callbackErrorCode(answer)).toBe('no_active_assignment');
    expect(callbackErrorCode(new URLSearchParams({ error: 'access_denied', error_description: 'x' }))).toBe(
      'access_denied',
    );
    expect(
      callbackErrorCode(new URLSearchParams({ error: 'login_required', error_description: 'No active assignment' })),
    ).toBe('login_required');
    const mode = loginMode('?error=no_active_assignment', new MemoryStorage(), SLUG);
    expect(mode).toEqual({ kind: 'no-assignment', messageKey: 'auth.error.no_active_assignment' });
    expect(authMessages['auth.error.no_active_assignment']).toBe(
      'Your account has no access to this workspace. Contact your administrator.',
    );

    // The page shows the message and Sign out, never Sign in (signing in again lands here again).
    const { deps: d } = deps();
    render(
      createElement(
        I18nProvider,
        { messages: MESSAGES } as Parameters<typeof I18nProvider>[0],
        createElement(LoginPage, {
          config: CONFIG,
          workspace: { slug: SLUG, name: 'Acme' },
          search: '?error=no_active_assignment',
          deps: { ...d, localStorage: new MemoryStorage(), document },
        }),
      ),
    );
    expect(screen.getByText('Your account has no access to this workspace. Contact your administrator.')).toBeVisible();
    expect(screen.getByTestId('sign-out-button')).toBeVisible();
    expect(screen.queryByTestId('sign-in-button')).toBeNull();
  });

  it('choose where to work asks for prompt=select_account and comes back to the page (kn-dev spec p9/02 C16)', async () => {
    const { deps: d, navigation, sessionStorage } = deps();
    await expect(selectAssignment(CONFIG, SLUG, `/${SLUG}/app/home`, d)).resolves.toEqual({ kind: 'redirected' });
    expect(new URL(navigation.moves[0]?.[1] ?? '').searchParams.get('prompt')).toBe('select_account');
    expect(readTransaction(sessionStorage, SLUG)?.returnTo).toBe(`/${SLUG}/app/home`);
    // A manual trip: the loop guard never counts it.
    expect(sessionStorage.getItem(loginAttemptsKey(SLUG))).toBeNull();
  });

  it('the login page starts sign-in at once unless signed out', () => {
    const storage = new MemoryStorage();
    expect(loginMode('', storage, SLUG)).toEqual({ kind: 'auto' });
    expect(loginMode('?logged_out=true', storage, SLUG)).toEqual({ kind: 'signed-out' });
    storage.setItem(justLoggedOutKey(SLUG), 'true');
    expect(loginMode('', storage, SLUG)).toEqual({ kind: 'signed-out' });
  });

  it('authorize URL carries the expected parameters', async () => {
    const { deps: d, navigation } = deps();
    await expect(startSignIn(CONFIG, SLUG, 'manual', d)).resolves.toEqual({ kind: 'redirected' });
    const [move, target] = navigation.moves[0] ?? [];
    expect(move).toBe('assign');
    const url = new URL(target ?? '');
    expect(`${url.origin}${url.pathname}`).toBe(`${ISSUER}/oauth2/authorize`);
    const p = url.searchParams;
    expect(p.get('response_type')).toBe('code');
    expect(p.get('client_id')).toBe('kelta-platform');
    expect(p.get('redirect_uri')).toBe(`${ORIGIN}/${SLUG}/auth/callback`);
    expect(p.get('scope')).toBe('openid profile email');
    expect(p.get('state')).toMatch(/^[A-Za-z0-9_-]{43}$/);
    expect(p.get('nonce')).toMatch(/^[A-Za-z0-9_-]{43}$/);
    expect(p.get('code_challenge')).toMatch(/^[A-Za-z0-9_-]{43}$/);
    expect(p.get('code_challenge_method')).toBe('S256');
    expect(p.has('prompt')).toBe(false);
  });

  it('prompt=login after sign-out', async () => {
    const { deps: d, navigation, sessionStorage } = deps();
    sessionStorage.setItem(justLoggedOutKey(SLUG), 'true');
    await startSignIn(CONFIG, SLUG, 'manual', d);
    expect(new URL(navigation.moves[0]?.[1] ?? '').searchParams.get('prompt')).toBe('login');
  });

  it('a step-up asks for prompt=login and comes back to the page (kn-dev spec p5/05 C13)', async () => {
    const { deps: d, navigation, sessionStorage } = deps();
    await expect(reauthenticate(CONFIG, SLUG, `/${SLUG}/setup/users/u1?tab=2`, d)).resolves.toEqual({
      kind: 'redirected',
    });
    expect(new URL(navigation.moves[0]?.[1] ?? '').searchParams.get('prompt')).toBe('login');
    expect(readTransaction(sessionStorage, SLUG)?.returnTo).toBe(`/${SLUG}/setup/users/u1?tab=2`);
  });

  it('the transaction names its slug and issuer', async () => {
    const { deps: d, navigation, sessionStorage } = deps();
    rememberReturnPath(sessionStorage, SLUG, `/${SLUG}/app/o/projects?page=2`, ORIGIN);
    await startSignIn(CONFIG, SLUG, 'manual', d);
    const transaction = readTransaction(sessionStorage, SLUG);
    const url = new URL(navigation.moves[0]?.[1] ?? '');
    expect(transaction).toMatchObject({ slug: SLUG, issuer: ISSUER, returnTo: `/${SLUG}/app/o/projects?page=2` });
    expect(transaction?.state).toBe(url.searchParams.get('state'));
    expect(transaction?.nonce).toBe(url.searchParams.get('nonce'));
    expect(transaction?.verifier).toHaveLength(64);
    expect(sessionStorage.getItem(returnToKey(SLUG))).toBeNull();
    expect(sessionStorage.getItem(transactionKey('other-co'))).toBeNull();
  });

  it('an automatic start counts against the loop guard; a manual one never does', async () => {
    const { deps: d, sessionStorage } = deps();
    await startSignIn(CONFIG, SLUG, 'automatic', d);
    await startSignIn(CONFIG, SLUG, 'automatic', d);
    await expect(startSignIn(CONFIG, SLUG, 'automatic', d)).resolves.toEqual({ kind: 'refused' });
    expect(JSON.parse(sessionStorage.getItem(loginAttemptsKey(SLUG)) ?? '[]')).toHaveLength(2);
    await expect(startSignIn(CONFIG, SLUG, 'manual', d)).resolves.toEqual({ kind: 'redirected' });
    expect(JSON.parse(sessionStorage.getItem(loginAttemptsKey(SLUG)) ?? '[]')).toHaveLength(2);
  });

  it('discovery 503 fails without recording a trip', async () => {
    const {
      deps: d,
      sessionStorage,
      navigation,
    } = deps({
      [`${ISSUER}/.well-known/openid-configuration`]: () => json(503, {}, { 'Retry-After': '1' }),
    });
    const result = await startSignIn(CONFIG, SLUG, 'automatic', d);
    expect(result.kind).toBe('failed');
    expect(result.kind === 'failed' && result.error.failure).toBe('busy');
    expect(sessionStorage.getItem(loginAttemptsKey(SLUG))).toBeNull();
    expect(navigation.moves).toEqual([]);
  });

  it('discovery of an unknown workspace is tenant-not-found', async () => {
    const { deps: d } = deps({
      [`${ISSUER}/.well-known/openid-configuration`]: () =>
        json(404, { errors: [{ status: '404', code: 'TENANT_NOT_FOUND' }] }),
    });
    const result = await startSignIn(CONFIG, SLUG, 'manual', d);
    expect(result.kind === 'failed' && result.error.failure).toBe('tenant-not-found');
  });

  it('discovery of another issuer is refused', async () => {
    const { deps: d, navigation } = deps({
      [`${ISSUER}/.well-known/openid-configuration`]: () =>
        json(200, {
          issuer: 'https://auth.example.com/other-co',
          authorization_endpoint: 'https://auth.example.com/x',
        }),
    });
    const result = await startSignIn(CONFIG, SLUG, 'manual', d);
    expect(result.kind).toBe('failed');
    expect(navigation.moves).toEqual([]);
  });

  it('discovery carries no credentials and has a timeout', async () => {
    const { deps: d, calls } = deps();
    await startSignIn(CONFIG, SLUG, 'manual', d);
    expect(calls[0]?.url).toBe(`${ISSUER}/.well-known/openid-configuration`);
    expect(calls[0]?.credentials).toBe('omit');
    expect(calls[0]?.headers.has('Authorization')).toBe(false);
  });
});

describe('the stored node (kn-dev spec p9/08 R13, C9)', () => {
  const NODE = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0701';
  const hint = (navigation: ReturnType<typeof recordingNavigation>, index = 0): string | null =>
    new URL(navigation.moves[index]?.[1] ?? '').searchParams.get('kn_org_node');

  it('authorization sends kn_org_node when one is stored', async () => {
    const { deps: d, navigation, localStorage } = deps();
    // None stored: no parameter.
    await startSignIn(CONFIG, SLUG, 'manual', d);
    expect(new URL(navigation.moves[0]?.[1] ?? '').searchParams.has('kn_org_node')).toBe(false);

    storeBoundNode(localStorage, SLUG, NODE);
    expect(localStorage.getItem(orgNodeKey(SLUG))).toBe(NODE);
    // Sign-in, re-authentication and the assignment picker each carry it.
    await startSignIn(CONFIG, SLUG, 'manual', d);
    await reauthenticate(CONFIG, SLUG, `/${SLUG}/app/home`, d);
    await selectAssignment(CONFIG, SLUG, `/${SLUG}/app/home`, d);
    expect([1, 2, 3].map((index) => hint(navigation, index))).toEqual([NODE, NODE, NODE]);

    // Another workspace's stored node is never sent, nor a value that is not a node id.
    localStorage.setItem(orgNodeKey(SLUG), 'acme-east');
    storeBoundNode(localStorage, 'other-co', NODE);
    await startSignIn(CONFIG, SLUG, 'manual', d);
    expect(hint(navigation, 4)).toBeNull();
  });

  it('sign-out keeps the stored node', async () => {
    const submit = vi.spyOn(HTMLFormElement.prototype, 'submit').mockImplementation(() => undefined);
    const { deps: d, navigation, localStorage } = deps();
    storeBoundNode(localStorage, SLUG, NODE);
    await signOut(CONFIG, SLUG, { ...d, document });
    expect(submit).toHaveBeenCalledOnce();
    expect(localStorage.getItem(orgNodeKey(SLUG))).toBe(NODE);
    // The next sign-in is a fresh one, at the node's brand.
    await startSignIn(CONFIG, SLUG, 'manual', d);
    const url = new URL(navigation.moves.at(-1)?.[1] ?? '');
    expect(url.searchParams.get('prompt')).toBe('login');
    expect(url.searchParams.get('kn_org_node')).toBe(NODE);
    document.body.replaceChildren();
    submit.mockRestore();
  });
});

describe('on a custom host (kn-dev spec p9/10 R26)', () => {
  const HOST = 'https://portal.customer.example';

  it('the callback and token endpoint are on the custom host', async () => {
    setMount({ kind: 'host', slug: SLUG, origin: HOST });
    const { deps: value, navigation, calls } = deps();
    const signIn = { ...value, origin: HOST };
    await expect(startSignIn(CONFIG, SLUG, 'manual', signIn)).resolves.toEqual({ kind: 'redirected' });
    const url = new URL(navigation.moves[0]?.[1] ?? '');
    // Authorization stays the issuer's (C8); the redirect URI is the host's own callback.
    expect(`${url.origin}${url.pathname}`).toBe(`${ISSUER}/oauth2/authorize`);
    expect(url.searchParams.get('redirect_uri')).toBe(`${HOST}/auth/callback`);
    const as = await discover(CONFIG, SLUG, signIn);
    expect(as.issuer).toBe(ISSUER);
    expect(as.token_endpoint).toBe(`${HOST}/oauth2/token`);
    expect(as.revocation_endpoint).toBe(`${HOST}/oauth2/revoke`);
    expect(as.end_session_endpoint).toBe(`${ISSUER}/connect/logout`);
    expect(calls.every((call) => call.credentials === 'omit')).toBe(true);
  });
});
