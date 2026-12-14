import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { createElement } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { App } from '../app/App.tsx';
import type { AppDeps } from '../app/deps.ts';
import { localLocks } from '../auth/locks.ts';
import type { ApiSession } from '../auth/session.ts';
import { readSession, writeSession } from '../auth/storage.ts';
import { saveTransaction } from '../auth/transaction.ts';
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
import { listWorkspaces } from '../workspaces/recent.ts';
import { type BootDeps, runBoot } from './machine.ts';
import type { ApiErrorLike, BootApi, BootApiResponse } from './ports.ts';

// oauth4webapi checks ID token times against the real clock.
const NOW = Date.now();

type Answer = { status: number; body: unknown } | { error: ApiErrorLike };
type Route = (call: { authorized: boolean }) => Answer;

const ok = (body: unknown): Answer => ({ status: 200, body });
const fail = (status: number | null, code: string | null = null, kind: ApiErrorLike['kind'] = 'http'): Answer => ({
  error: { kind, status, code, requestId: 'req-1' },
});

/** The fake's key for `GET /api/me?include=permissions`. */
const ME = '/api/me?include=permissions';

function meDocument(): Record<string, unknown> {
  return {
    jsonapi: { version: '1.1' },
    data: {
      type: 'principals',
      id: 'u1',
      attributes: {
        email: 'admin@example.com',
        displayName: 'Ada Admin',
        userType: 'STANDARD',
        status: 'ACTIVE',
        platformAdmin: false,
      },
      relationships: {
        user: { data: { type: 'users', id: 'u1' } },
        profile: { data: { type: 'profiles', id: 'p1' } },
        orgAssignment: { data: { type: 'org-assignments', id: 'a1' } },
        tenant: { data: { type: 'tenants', id: 't1' } },
        permissions: {
          data: { type: 'principal-permissions', id: 'u1' },
          links: { related: `/${SLUG}/api/me/permissions` },
        },
      },
      links: { self: `/${SLUG}/api/me` },
    },
    included: [
      {
        type: 'principal-permissions',
        id: 'u1',
        attributes: { systemPermissions: { VIEW_SETUP: true }, objectPermissions: {}, fieldPermissions: {} },
        links: { self: `/${SLUG}/api/me/permissions` },
      },
    ],
  };
}

const tenantsOk = () => ok({ data: [{ type: 'tenants', id: 't1', attributes: { name: 'Acme', slug: SLUG } }] });
const signedInRoutes = (): Record<string, Route> => ({
  '/api/tenants': tenantsOk,
  // The caller and its permissions in one call (spec p2/40 → Non-resource endpoints).
  [ME]: () => ok(meDocument()),
  '/api/me/settings': () =>
    ok({
      data: [
        {
          type: 'effective-settings',
          id: 'ui.http.timeout-ms',
          attributes: { key: 'ui.http.timeout-ms', value: 45_000 },
        },
      ],
    }),
  // The caller's copy (kn-dev spec p2/41 → Copy): the app's data catalog.
  '/api/ui/messages': () =>
    ok({
      data: {
        type: 'ui-message-catalogs',
        id: 'en',
        attributes: { locale: 'en', messages: { 'core.approvals.submit': 'Submit for approval' } },
      },
    }),
  // The caller's routes and the categories they name, in relationship order (spec p2/09a C2).
  '/api/ui/manifest': () =>
    ok({
      jsonapi: { version: '1.1' },
      data: {
        type: 'ui-manifests',
        id: 'u1',
        relationships: {
          routes: {
            data: [
              { type: 'ui-routes', id: 'r1' },
              { type: 'ui-routes', id: 'r2' },
            ],
          },
          setupCategories: { data: [{ type: 'ui-setup-categories', id: 'c1' }] },
        },
        links: { self: `/${SLUG}/api/ui/manifest` },
      },
      included: [
        {
          type: 'ui-setup-categories',
          id: 'c1',
          attributes: { name: 'dataModel', displayName: 'Data model', group: 'core' },
        },
        {
          type: 'ui-routes',
          id: 'r2',
          attributes: { name: 'core.setup', path: '/setup', permissions: ['VIEW_SETUP'] },
        },
        {
          type: 'ui-routes',
          id: 'r1',
          attributes: {
            name: 'core.app.home',
            path: '/app/home',
            area: 'app',
            chrome: 'app',
            target: { kind: 'component', ref: 'shell.app-home' },
          },
        },
        { type: 'ui-routes', id: 'r9', attributes: { name: 'unlinked', path: '/unlinked' } },
      ],
    }),
});

/**
 * A fake of `@kn/sdk`'s client: a token only with a session; with a session, a 401 asks for one
 * refresh, sends once more, then calls `unauthorized()` (interfaces.md).
 */
function fakeApiFactory(routes: Record<string, Route>) {
  const calls: Array<{ path: string; authorized: boolean; withSession: boolean }> = [];
  const apiFor = (_slug: string, session?: ApiSession): BootApi => {
    const send = async <T>(target: string, query?: Readonly<Record<string, string>>): Promise<BootApiResponse<T>> => {
      const path = query === undefined ? target : `${target}?${new URLSearchParams(query).toString()}`;
      for (let attempt = 0; ; attempt += 1) {
        const authorized = session?.accessToken() !== undefined;
        calls.push({ path, authorized, withSession: session !== undefined });
        const route = routes[path];
        const answer: Answer = route === undefined ? fail(404, 'NOT_FOUND') : route({ authorized });
        if ('error' in answer) {
          if (answer.error.status === 401 && session !== undefined) {
            if (attempt === 0 && (await session.refresh())) {
              continue;
            }
            session.unauthorized();
          }
          throw answer.error;
        }
        return { status: answer.status, data: answer.body as T, etag: null, requestId: null };
      }
    };
    return {
      get: (path, options) => send(path, options?.query),
      getLink: (link) => send(link),
      post: (path) => send(`POST ${path}`),
    };
  };
  return { apiFor, calls };
}

function make(options: { path?: string; routes?: Record<string, Route>; issuer?: Record<string, Handler> } = {}) {
  const path = new URL(options.path ?? `/${SLUG}/app/home`, ORIGIN);
  const { fetch, calls: issuerCalls } = fakeFetch(options.issuer ?? discoveryRoute());
  const { apiFor, calls } = fakeApiFactory(options.routes ?? signedInRoutes());
  const navigation = recordingNavigation();
  const localStorage = new MemoryStorage();
  const sessionStorage = new MemoryStorage();
  const sleeps: number[] = [];
  const setTimeoutMs = vi.fn();
  const deps: BootDeps = {
    location: { pathname: path.pathname, search: path.search, hash: '' },
    fetch,
    timeoutMs: () => 30_000,
    localStorage,
    sessionStorage,
    navigation,
    locks: localLocks(),
    now: () => NOW,
    origin: ORIGIN,
    sleep: async (ms) => {
      sleeps.push(ms);
    },
    isSecureContext: () => true,
    apiFor,
    setTimeoutMs,
    loadConfig: async () => CONFIG,
    // A platform host (kn-dev spec p9/10 R26): custom-host mode is boot/host.test.ts's.
    loadHost: async () => ({ kind: 'platform' }),
  };
  return { deps, calls, issuerCalls, navigation, localStorage, sessionStorage, sleeps, setTimeoutMs };
}

function signIn(storage: Storage, overrides: Record<string, unknown> = {}) {
  writeSession(storage, SLUG, {
    accessToken: 'access-1',
    idToken: idToken({}, NOW),
    expiresAt: NOW + 3_600_000,
    refreshExpiresAt: NOW + 86_400_000,
    issuer: ISSUER,
    ...overrides,
  });
}

describe('boot', () => {
  it('pre-sign-in requests never carry Authorization', async () => {
    const t = make();
    await expect(runBoot(t.deps)).resolves.toEqual({ kind: 'redirecting' });
    expect(t.calls).toEqual([{ path: '/api/tenants', authorized: false, withSession: false }]);
    expect(t.navigation.moves).toEqual([['assign', `/${SLUG}/login`]]);
    expect(t.sessionStorage.getItem(`kelta_auth_return_to:${SLUG}`)).toBe(`/${SLUG}/app/home`);
  });

  it('a 401 before a session shows bootstrap-error', async () => {
    const t = make({ routes: { '/api/tenants': () => fail(401, 'UNAUTHORIZED') } });
    await expect(runBoot(t.deps)).resolves.toEqual({
      kind: 'bootstrap-error',
      reason: 'unauthorized-before-session',
      requestId: 'req-1',
    });
    expect(t.navigation.moves).toEqual([]);
  });

  it('reaches Ready only when every load succeeded, following links.next', async () => {
    const t = make();
    signIn(t.localStorage);
    const state = await runBoot(t.deps);
    expect(state.kind).toBe('ready');
    if (state.kind !== 'ready') return;
    expect(state.workspace).toEqual({ slug: SLUG, name: 'Acme' });
    expect(state.loads.routes.map((r) => r.name)).toEqual(['core.app.home', 'core.setup']);
    expect(state.loads.routes[1]?.permissions).toEqual(['VIEW_SETUP']);
    expect(state.loads.setupCategories.map((c) => c.name)).toEqual(['dataModel']);
    // A manifest without a theme is the built-in one (kn-dev spec p2/23).
    expect(state.loads.theme).toBeNull();
    expect(state.loads.permissions.systemPermissions).toEqual({ VIEW_SETUP: true });
    expect(state.loads.principal).toEqual({
      userId: 'u1',
      email: 'admin@example.com',
      displayName: 'Ada Admin',
      profileId: 'p1',
      orgAssignmentId: 'a1',
      orgNodeId: null,
      bindingNodeId: null,
      timeZone: null,
      locale: null,
    });
    expect(t.setTimeoutMs).toHaveBeenCalledWith(45_000);
    expect(state.loads.messages).toEqual({ 'core.approvals.submit': 'Submit for approval' });
    // Only the signed-in loads carry the token.
    expect(
      t.calls
        .filter((c) => c.authorized)
        .map((c) => c.path)
        .sort(),
    ).toEqual([ME, '/api/me/settings', '/api/ui/manifest', '/api/ui/messages'].sort());
    expect(t.calls.find((c) => c.path === '/api/tenants')?.authorized).toBe(false);
    expect(listWorkspaces(t.localStorage)).toEqual([
      { slug: SLUG, name: 'Acme', users: [{ email: 'admin@example.com', name: 'Ada Admin' }], lastUsedAt: NOW },
    ]);
  });

  it('boot stores the bound node, and clears it at the root', async () => {
    // kn-dev spec p9/08 R13: the next authorization request names the node in `kn_org_node`.
    const TENANT = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0001';
    const NODE = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0701';
    const boundAt = (node: string) => () => {
      const doc = meDocument();
      const data = doc.data as { relationships: Record<string, unknown> };
      data.relationships.tenant = { data: { type: 'tenants', id: TENANT } };
      data.relationships.orgNode = { data: { type: 'org-nodes', id: node } };
      return ok(doc);
    };
    const atNode = make({ routes: { ...signedInRoutes(), [ME]: boundAt(NODE) } });
    signIn(atNode.localStorage);
    const state = await runBoot(atNode.deps);
    expect(state.kind === 'ready' && state.loads.principal.orgNodeId).toBe(NODE);
    expect(state.kind === 'ready' && state.loads.principal.bindingNodeId).toBe(NODE);
    expect(atNode.localStorage.getItem(`kelta_org_node:${SLUG}`)).toBe(NODE);

    // A root binding (the node's id is the tenant's) removes it: the next sign-in sends none.
    const atRoot = make({ routes: { ...signedInRoutes(), [ME]: boundAt(TENANT) } });
    signIn(atRoot.localStorage);
    atRoot.localStorage.setItem(`kelta_org_node:${SLUG}`, NODE);
    const root = await runBoot(atRoot.deps);
    expect(root.kind === 'ready' && root.loads.principal.orgNodeId).toBeNull();
    // The shared core still binds `{"$user": "orgNode"}` to the root node (kn-dev spec p9/13 R5).
    expect(root.kind === 'ready' && root.loads.principal.bindingNodeId).toBe(TENANT);
    expect(atRoot.localStorage.getItem(`kelta_org_node:${SLUG}`)).toBeNull();
  });

  it('a failed /api/me load stops boot', async () => {
    const routes = { ...signedInRoutes(), [ME]: () => fail(500, 'INTERNAL') };
    const t = make({ routes });
    signIn(t.localStorage);
    await expect(runBoot(t.deps)).resolves.toEqual({ kind: 'bootstrap-error', reason: 'busy', requestId: 'req-1' });
    expect(t.navigation.moves).toEqual([]);
    expect(readSession(t.localStorage, SLUG, ISSUER)).not.toBeNull();
  });

  it('a failed copy read leaves the catalog empty: boot goes on (kn-dev spec p3/12)', async () => {
    const t = make({ routes: { ...signedInRoutes(), '/api/ui/messages': () => fail(503, 'UNAVAILABLE') } });
    signIn(t.localStorage);
    const state = await runBoot(t.deps);
    expect(state.kind).toBe('ready');
    expect(state.kind === 'ready' ? state.loads.messages : undefined).toBeNull();
  });

  it('a 403 on a boot load shows access denied with the ID token email, never sign-in', async () => {
    const routes = { ...signedInRoutes(), '/api/me/settings': () => fail(403, 'FORBIDDEN') };
    const t = make({ routes });
    signIn(t.localStorage);
    const state = await runBoot(t.deps);
    expect(state).toMatchObject({
      kind: 'access-denied',
      email: 'admin@example.com',
      workspace: { name: 'Acme' },
      chooseWhere: false,
    });
    expect(t.navigation.moves).toEqual([]);
  });

  it('a refused boot offers choose where to work', async () => {
    // The edge refuses a binding below the root off its allow-list (kn-dev spec p9/02 R28, C16).
    const routes = { ...signedInRoutes(), '/api/me/settings': () => fail(403, 'ORG_NODE_NOT_ENFORCED') };
    const t = make({ routes });
    signIn(t.localStorage);
    await expect(runBoot(t.deps)).resolves.toMatchObject({
      kind: 'access-denied',
      email: 'admin@example.com',
      chooseWhere: true,
    });
    // Nothing left the page: "Choose where to work" is the user's click, and the session stays.
    expect(t.navigation.moves).toEqual([]);
    expect(readSession(t.localStorage, SLUG, ISSUER)).not.toBeNull();

    // The page offers it; the click signs in again with the issuer's picker and comes back here.
    const deps: AppDeps = { ...t.deps, document, window, bundles: {} as AppDeps['bundles'] };
    render(createElement(App, { deps }));
    await userEvent.setup().click(await screen.findByTestId('choose-where-to-work'));
    await waitFor(() => expect(t.navigation.moves).toHaveLength(1));
    const url = new URL(t.navigation.moves[0]?.[1] ?? '');
    expect(url.searchParams.get('prompt')).toBe('select_account');
    expect(JSON.parse(t.sessionStorage.getItem(`kelta_auth_transaction:${SLUG}`) ?? '{}').returnTo).toBe(
      `/${SLUG}/app/home`,
    );
  });

  it('a 403 on /api/me (no API_ACCESS) shows access denied, never sign-in', async () => {
    const t = make({ routes: { ...signedInRoutes(), [ME]: () => fail(403, 'FORBIDDEN') } });
    signIn(t.localStorage);
    await expect(runBoot(t.deps)).resolves.toMatchObject({ kind: 'access-denied', email: 'admin@example.com' });
    expect(t.navigation.moves).toEqual([]);
    expect(readSession(t.localStorage, SLUG, ISSUER)).not.toBeNull();
  });

  it('an /api/me answer without its permissions stops boot rather than guess', async () => {
    const { included: _included, ...withoutPermissions } = meDocument();
    const t = make({ routes: { ...signedInRoutes(), [ME]: () => ok(withoutPermissions) } });
    signIn(t.localStorage);
    await expect(runBoot(t.deps)).resolves.toMatchObject({ kind: 'bootstrap-error', reason: 'unexpected' });
    expect(t.navigation.moves).toEqual([]);
  });

  it('TENANT_NOT_FOUND shows workspace not available, with no trip', async () => {
    const t = make({ routes: { '/api/tenants': () => fail(404, 'TENANT_NOT_FOUND') } });
    signIn(t.localStorage);
    await expect(runBoot(t.deps)).resolves.toEqual({ kind: 'workspace-unavailable', slug: SLUG });
    expect(t.navigation.moves).toEqual([]);
    expect(readSession(t.localStorage, SLUG, ISSUER)).not.toBeNull();
    const later = make({ routes: { ...signedInRoutes(), [ME]: () => fail(404, 'TENANT_NOT_FOUND') } });
    signIn(later.localStorage);
    await expect(runBoot(later.deps)).resolves.toEqual({ kind: 'workspace-unavailable', slug: SLUG });
  });

  it('a 503 or a network failure during boot shows retry, not sign-in', async () => {
    const busy = make({ routes: { '/api/tenants': () => fail(503, 'SERVICE_UNAVAILABLE') } });
    signIn(busy.localStorage);
    await expect(runBoot(busy.deps)).resolves.toMatchObject({ kind: 'bootstrap-error', reason: 'busy' });
    const offline = make({ routes: { ...signedInRoutes(), '/api/ui/manifest': () => fail(null, null, 'network') } });
    signIn(offline.localStorage);
    await expect(runBoot(offline.deps)).resolves.toMatchObject({ kind: 'bootstrap-error', reason: 'network' });
    expect([...busy.navigation.moves, ...offline.navigation.moves]).toEqual([]);
    expect(readSession(offline.localStorage, SLUG, ISSUER)).not.toBeNull();
  });

  it('a stored session of another issuer is discarded', async () => {
    const t = make();
    signIn(t.localStorage, { issuer: 'https://old.example.com/acme-co' });
    await expect(runBoot(t.deps)).resolves.toEqual({ kind: 'redirecting' });
    expect(t.navigation.moves).toEqual([['assign', `/${SLUG}/login`]]);
    expect(t.localStorage.getItem(`kelta_auth_tokens:${SLUG}`)).toBeNull();
  });

  it('an expired session without refresh goes to sign-in', async () => {
    const t = make();
    signIn(t.localStorage, { expiresAt: NOW - 1, refreshExpiresAt: NOW - 1 });
    await expect(runBoot(t.deps)).resolves.toEqual({ kind: 'redirecting' });
    expect(t.navigation.moves).toEqual([['assign', `/${SLUG}/login`]]);
    expect(t.issuerCalls).toEqual([]);
  });

  it('an expired access token is refreshed before the loads', async () => {
    const t = make({
      issuer: {
        ...discoveryRoute(),
        [`${ISSUER}/oauth2/token`]: () =>
          json(200, {
            access_token: 'fresh',
            token_type: 'Bearer',
            expires_in: 3600,
            refresh_expires_in: 7200,
            id_token: idToken({}, NOW),
          }),
      },
    });
    signIn(t.localStorage, { expiresAt: NOW - 1 });
    const state = await runBoot(t.deps);
    expect(state.kind).toBe('ready');
    expect(readSession(t.localStorage, SLUG, ISSUER)?.accessToken).toBe('fresh');
  });

  it('an invalid refresh token at boot leads to one sign-in', async () => {
    const t = make({
      issuer: { ...discoveryRoute(), [`${ISSUER}/oauth2/token`]: () => json(400, { error: 'invalid_grant' }) },
    });
    signIn(t.localStorage, { expiresAt: NOW - 1 });
    await expect(runBoot(t.deps)).resolves.toEqual({ kind: 'redirecting' });
    expect(t.navigation.moves).toEqual([['assign', `/${SLUG}/login`]]);
    expect(t.localStorage.getItem(`kelta_auth_tokens:${SLUG}`)).toBeNull();
  });

  it('at most 3 automatic retries, Retry-After capped at 10 s', async () => {
    const t = make({
      issuer: { ...discoveryRoute(), [`${ISSUER}/oauth2/token`]: () => json(503, {}, { 'Retry-After': '30' }) },
    });
    signIn(t.localStorage, { expiresAt: NOW - 1 });
    await expect(runBoot(t.deps)).resolves.toEqual({ kind: 'bootstrap-error', reason: 'busy', requestId: null });
    expect(t.issuerCalls.filter((c) => c.url.endsWith('/oauth2/token'))).toHaveLength(4);
    expect(t.sleeps).toEqual([10_000, 10_000, 10_000]);
    // The session is kept for the Retry.
    expect(readSession(t.localStorage, SLUG, ISSUER)).not.toBeNull();
    expect(t.navigation.moves).toEqual([]);
  });

  it('a 401 on every signed-in call stops after one trip to the login page', async () => {
    const routes: Record<string, Route> = { '/api/tenants': tenantsOk };
    for (const path of [ME, '/api/me/settings', '/api/ui/manifest']) {
      routes[path] = () => fail(401, 'UNAUTHORIZED');
    }
    const t = make({
      routes,
      issuer: {
        ...discoveryRoute(),
        [`${ISSUER}/oauth2/token`]: () =>
          json(200, {
            access_token: 'fresh',
            token_type: 'Bearer',
            expires_in: 3600,
            refresh_expires_in: 7200,
            id_token: idToken({}, NOW),
          }),
      },
    });
    signIn(t.localStorage);
    await expect(runBoot(t.deps)).resolves.toEqual({ kind: 'redirecting' });
    expect(t.navigation.moves).toEqual([['assign', `/${SLUG}/login`]]);
    expect(t.localStorage.getItem(`kelta_auth_tokens:${SLUG}`)).toBeNull();
  });

  it('completes the callback, then boots at the return path', async () => {
    const t = make({
      path: `/${SLUG}/auth/callback?code=c1&state=s1&iss=${encodeURIComponent(ISSUER)}`,
      issuer: {
        ...discoveryRoute(),
        [`${ISSUER}/oauth2/token`]: () =>
          json(200, {
            access_token: 'access-cb',
            token_type: 'Bearer',
            expires_in: 3600,
            id_token: idToken({ nonce: 'n1' }, NOW),
          }),
      },
    });
    saveTransaction(t.sessionStorage, {
      slug: SLUG,
      issuer: ISSUER,
      state: 's1',
      nonce: 'n1',
      verifier: 'v'.repeat(64),
      returnTo: `/${SLUG}/setup`,
    });
    const state = await runBoot(t.deps);
    expect(state.kind).toBe('ready');
    expect(t.navigation.moves).toEqual([['replaceUrl', `/${SLUG}/setup`]]);
    expect(t.calls[0]?.path).toBe('/api/tenants');
  });

  it('the login page is a shell page with the workspace name', async () => {
    const t = make({ path: `/${SLUG}/login` });
    await expect(runBoot(t.deps)).resolves.toEqual({
      kind: 'login',
      config: CONFIG,
      workspace: { slug: SLUG, name: 'Acme' },
    });
    expect(t.calls).toEqual([{ path: '/api/tenants', authorized: false, withSession: false }]);
  });

  it('the chooser makes no API call', async () => {
    const t = make({ path: '/' });
    await expect(runBoot(t.deps)).resolves.toEqual({ kind: 'chooser', config: CONFIG });
    expect(t.calls).toEqual([]);
  });

  it('a first segment that is no slug is workspace-unavailable', async () => {
    const t = make({ path: '/Not_A_Slug/app' });
    await expect(runBoot(t.deps)).resolves.toEqual({ kind: 'workspace-unavailable', slug: null });
  });

  it('a config failure and an insecure context are bootstrap errors', async () => {
    const t = make();
    await expect(runBoot({ ...t.deps, loadConfig: () => Promise.reject(new Error('x')) })).resolves.toMatchObject({
      kind: 'bootstrap-error',
      reason: 'config',
    });
    await expect(runBoot({ ...t.deps, isSecureContext: () => false })).resolves.toMatchObject({
      kind: 'bootstrap-error',
      reason: 'insecure',
    });
  });
});

describe('safe mode at boot (kn-dev spec p2/41 → Safe mode)', () => {
  const safeRoutes = (entry: Route = () => ({ status: 201, body: { data: { type: 'ui-safe-entries' } } })) => {
    const routes = signedInRoutes();
    return {
      ...routes,
      'POST /api/ui/safe/entries': entry,
      '/api/ui/safe/manifest': routes['/api/ui/manifest'] as Route,
    };
  };

  it('?safe-mode=1 posts the entry first, then reads the safe manifest and remembers the principal', async () => {
    const t = make({ path: `/${SLUG}/setup?safe-mode=1`, routes: safeRoutes() });
    signIn(t.localStorage);
    const state = await runBoot(t.deps);
    expect(state.kind).toBe('ready');
    if (state.kind !== 'ready') return;
    expect(state.loads.safeMode).toBe(true);
    const paths = t.calls.map((call) => call.path);
    expect(paths.indexOf('POST /api/ui/safe/entries')).toBeLessThan(paths.indexOf('/api/ui/safe/manifest'));
    expect(paths).not.toContain('/api/ui/manifest');
    expect(t.sessionStorage.getItem('kelta_safe_mode')).toBe(`${SLUG}:u1`);
  });

  it('a refused entry does not enter: the tenant manifest, nothing stored', async () => {
    const t = make({ path: `/${SLUG}/setup?safe-mode=1`, routes: safeRoutes(() => fail(404, 'NOT_FOUND')) });
    signIn(t.localStorage);
    const state = await runBoot(t.deps);
    expect(state.kind === 'ready' && state.loads.safeMode).toBe(false);
    expect(t.calls.map((call) => call.path)).toContain('/api/ui/manifest');
    expect(t.calls.map((call) => call.path)).not.toContain('/api/ui/safe/manifest');
    expect(t.sessionStorage.getItem('kelta_safe_mode')).toBeNull();
  });

  it('a later load in the tab stays in safe mode for the same principal, without a new entry', async () => {
    const t = make({ path: `/${SLUG}/setup`, routes: safeRoutes() });
    signIn(t.localStorage);
    t.sessionStorage.setItem('kelta_safe_mode', `${SLUG}:u1`);
    const state = await runBoot(t.deps);
    expect(state.kind === 'ready' && state.loads.safeMode).toBe(true);
    expect(t.calls.map((call) => call.path)).not.toContain('POST /api/ui/safe/entries');
  });

  it('another principal in the tab clears it and boots on the tenant manifest', async () => {
    const t = make({ path: `/${SLUG}/setup`, routes: safeRoutes() });
    signIn(t.localStorage);
    t.sessionStorage.setItem('kelta_safe_mode', `${SLUG}:someone-else`);
    const state = await runBoot(t.deps);
    expect(state.kind === 'ready' && state.loads.safeMode).toBe(false);
    expect(t.calls.map((call) => call.path)).toContain('/api/ui/manifest');
    expect(t.sessionStorage.getItem('kelta_safe_mode')).toBeNull();
  });

  it('a caller no longer eligible (404 on the safe manifest) boots normally', async () => {
    const routes = { ...safeRoutes(), '/api/ui/safe/manifest': () => fail(404, 'NOT_FOUND') };
    const t = make({ path: `/${SLUG}/setup`, routes });
    signIn(t.localStorage);
    t.sessionStorage.setItem('kelta_safe_mode', `${SLUG}:u1`);
    const state = await runBoot(t.deps);
    expect(state.kind === 'ready' && state.loads.safeMode).toBe(false);
    expect(t.sessionStorage.getItem('kelta_safe_mode')).toBeNull();
  });
});
