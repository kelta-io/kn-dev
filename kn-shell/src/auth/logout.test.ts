import { afterEach, describe, expect, it, vi } from 'vitest';
import { setMount } from '../boot/mount.ts';
import {
  CONFIG,
  discoveryDocument,
  discoveryRoute,
  fakeFetch,
  ISSUER,
  idToken,
  json,
  MemoryStorage,
  ORIGIN,
  recordingNavigation,
  SLUG,
} from '../testing/fakes.ts';
import {
  assignmentSwitchKey,
  CALLBACK_PROCESSED_KEY,
  draftPrefix,
  justLoggedOutKey,
  loginAttemptsKey,
  returnToKey,
  sessionKey,
  themeKey,
  transactionKey,
} from './keys.ts';
import { type SignOutDeps, signOut, submitEndSessionForm } from './logout.ts';
import { writeSession } from './storage.ts';

afterEach(() => {
  document.body.replaceChildren();
});

function make(routes = discoveryRoute()) {
  const { fetch, calls } = fakeFetch(routes);
  const localStorage = new MemoryStorage();
  const sessionStorage = new MemoryStorage();
  const navigation = recordingNavigation();
  writeSession(localStorage, SLUG, {
    accessToken: 'a',
    idToken: idToken(),
    expiresAt: Date.now() + 1000,
    refreshExpiresAt: Date.now() + 10_000,
    issuer: ISSUER,
  });
  writeSession(localStorage, 'other-co', {
    accessToken: 'b',
    idToken: 'x.y.z',
    expiresAt: 1,
    issuer: 'https://auth.example.com/other-co',
  });
  localStorage.setItem(themeKey(SLUG), '{}');
  localStorage.setItem(assignmentSwitchKey(SLUG), '1');
  localStorage.setItem(themeKey('other-co'), '{}');
  localStorage.setItem('kelta_recent_tenants', '[]');
  for (const key of [transactionKey(SLUG), loginAttemptsKey(SLUG), returnToKey(SLUG), CALLBACK_PROCESSED_KEY]) {
    sessionStorage.setItem(key, 'x');
  }
  const deps: SignOutDeps = {
    fetch,
    timeoutMs: () => 30_000,
    localStorage,
    sessionStorage,
    navigation,
    origin: ORIGIN,
    document,
  };
  return { deps, calls, localStorage, sessionStorage, navigation };
}

describe('sign-out', () => {
  it("clears this workspace's kept drafts and no other's (kn-dev spec p11/04 R4)", async () => {
    const { deps, sessionStorage } = make();
    const own = ['report:new:u1', 'report:r1:u1', 'flow:f1:u1', 'builder-samples:page'].map(
      (name) => `${draftPrefix(SLUG)}${name}`,
    );
    const other = `${draftPrefix('other-co')}report:new:u1`;
    for (const key of [...own, other]) sessionStorage.setItem(key, 'draft');
    await signOut(CONFIG, SLUG, deps);
    expect(own.filter((key) => sessionStorage.getItem(key) !== null)).toEqual([]);
    expect(sessionStorage.getItem(other)).toBe('draft');
  });

  it("sign-out clears the workspace's keys, then sets the flag", async () => {
    const submit = vi.spyOn(HTMLFormElement.prototype, 'submit').mockImplementation(() => undefined);
    const { deps, localStorage, sessionStorage } = make();
    await signOut(CONFIG, SLUG, deps);
    expect(localStorage.getItem(sessionKey(SLUG))).toBeNull();
    expect(localStorage.getItem(themeKey(SLUG))).toBeNull();
    expect(localStorage.getItem(assignmentSwitchKey(SLUG))).toBeNull();
    // Other workspaces and the remembered workspaces stay.
    expect(localStorage.getItem(sessionKey('other-co'))).not.toBeNull();
    expect(localStorage.getItem(themeKey('other-co'))).toBe('{}');
    expect(localStorage.getItem('kelta_recent_tenants')).toBe('[]');
    expect(sessionStorage.keys()).toEqual([justLoggedOutKey(SLUG)]);
    expect(submit).toHaveBeenCalledOnce();
  });

  it('sign-out posts a form built with DOM methods', async () => {
    const submitted: HTMLFormElement[] = [];
    vi.spyOn(HTMLFormElement.prototype, 'submit').mockImplementation(function (this: HTMLFormElement) {
      submitted.push(this);
    });
    const createElement = vi.spyOn(document, 'createElement');
    const { deps, navigation } = make();
    const hint = idToken();
    writeSession(deps.localStorage, SLUG, {
      accessToken: 'a',
      idToken: hint,
      expiresAt: 1,
      issuer: ISSUER,
    });
    await signOut(CONFIG, SLUG, deps);
    const form = submitted[0];
    expect(form?.method).toBe('post');
    expect(form?.action).toBe(`${ISSUER}/connect/logout`);
    const fields = Object.fromEntries(new FormData(form).entries());
    expect(fields).toEqual({
      id_token_hint: hint,
      client_id: 'kelta-platform',
      post_logout_redirect_uri: `${ORIGIN}/${SLUG}/login?logged_out=true`,
      state: expect.stringMatching(/^[A-Za-z0-9_-]{43}$/),
    });
    expect(createElement.mock.calls.map(([tag]) => tag)).toEqual(['form', 'input', 'input', 'input', 'input']);
    // Never a GET with the hint in a URL.
    expect(navigation.moves).toEqual([]);
    expect(form?.innerHTML).not.toContain('<script');
  });

  it('without an end-session endpoint it goes straight to the login page', async () => {
    const doc = discoveryDocument();
    delete doc.end_session_endpoint;
    const { deps, navigation } = make({ [`${ISSUER}/.well-known/openid-configuration`]: () => json(200, doc) });
    await signOut(CONFIG, SLUG, deps);
    expect(navigation.moves).toEqual([['assign', `${ORIGIN}/${SLUG}/login?logged_out=true`]]);
  });

  it('a discovery failure still signs out locally', async () => {
    const { deps, navigation, localStorage } = make({});
    await signOut(CONFIG, SLUG, deps);
    expect(localStorage.getItem(sessionKey(SLUG))).toBeNull();
    expect(navigation.moves).toEqual([['assign', `${ORIGIN}/${SLUG}/login?logged_out=true`]]);
  });

  it('submitEndSessionForm escapes nothing because it parses nothing', () => {
    vi.spyOn(HTMLFormElement.prototype, 'submit').mockImplementation(() => undefined);
    submitEndSessionForm(document, `${ISSUER}/connect/logout`, { state: '"><img src=x onerror=alert(1)>' });
    const input = document.querySelector('input');
    expect(input?.value).toBe('"><img src=x onerror=alert(1)>');
    expect(document.querySelector('img')).toBeNull();
  });
});

describe('sign-out on a custom host (kn-dev spec p9/10 R26)', () => {
  const HOST = 'https://portal.customer.example';

  it('sign-out revokes on the host before end-session', async () => {
    setMount({ kind: 'host', slug: SLUG, origin: HOST });
    const order: string[] = [];
    vi.spyOn(HTMLFormElement.prototype, 'submit').mockImplementation(function (this: HTMLFormElement) {
      order.push(`end-session ${this.action}`);
    });
    const { deps, calls } = make({
      ...discoveryRoute(),
      [`${HOST}/oauth2/revoke`]: () => {
        order.push('revoke');
        return new Response(null, { status: 200 });
      },
    });
    await signOut(CONFIG, SLUG, { ...deps, origin: HOST });
    expect(order).toEqual(['revoke', `end-session ${ISSUER}/connect/logout`]);
    const revoke = calls.find((call) => call.url === `${HOST}/oauth2/revoke`);
    expect(revoke?.method).toBe('POST');
    // The cookie client's revocation: the host's cookie, never a token parameter.
    expect(revoke?.credentials).toBe('include');
    expect(revoke?.body).toBe('client_id=kelta-platform');
    const form = document.querySelector('form');
    const fields = Object.fromEntries(new FormData(form ?? undefined).entries());
    expect(fields.post_logout_redirect_uri).toBe(`${HOST}/login?logged_out=true`);
  });

  it('a failed revocation still ends the session at the issuer', async () => {
    setMount({ kind: 'host', slug: SLUG, origin: HOST });
    const submit = vi.spyOn(HTMLFormElement.prototype, 'submit').mockImplementation(() => undefined);
    const { deps } = make({
      ...discoveryRoute(),
      [`${HOST}/oauth2/revoke`]: () => {
        throw new TypeError('offline');
      },
    });
    await signOut(CONFIG, SLUG, { ...deps, origin: HOST });
    expect(submit).toHaveBeenCalledOnce();
  });
});
