/**
 * Draft P6/03 sandboxes (kn-dev specs/p6/03-sandboxes.md §6, `A`): the requesting admin's
 * invitation to a new sandbox, the first password on the sandbox's claim page, the first sign-in,
 * and what the sandbox holds and does not hold. HTTP through the edge; mail through the disposable
 * MAILPIT_URL sink. Kelta Next only. The lifecycle through the parent's API is
 * acceptance/config/tests/sandboxes.spec.ts; internal rules are kn-core tests.
 *
 * The sandbox's issuer is OIDC_ISSUER with the parent's slug replaced by the sandbox's, and its
 * redirect URI is OIDC_REDIRECT_URI with the same replacement: the code-flow client is seeded in
 * every tenant by the core package. Every case archives its sandbox. A lost or expired invitation
 * is replaced by "Forgot password?" on the sandbox's sign-in page (spec p5/03), not by a route.
 */
import { wire, withCollectionPrefix } from '../../support/wire';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess } from '../../support/owned-record-access';
import { createHash, randomBytes } from 'node:crypto';
import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';
import { registerRunSecret } from '../../support/run-secrets.mjs';
import { appOrigin, Browser, formWith, newPassword, type Form, type Page } from '../support/auth';
import { hasId, mailIds, needsMailpit, nextLinkMail, requestReset, setPassword } from '../support/recovery';
import { admin, api, attrs, codes, env, isRecord, passwordMethod, patchRow, rows, show, type Client, type Json } from '../support/sign-in';
import { forSlice, sliceBuilt } from '../support/slices';

test.describe.configure({ mode: 'serial' });

const SANDBOXES = '/api/admin/sandboxes';
const SETTLE_MS = 180_000;

async function settleFixture(description: string, check: () => Promise<boolean>): Promise<void> {
  const deadline = Date.now() + 60_000;
  while (Date.now() < deadline) {
    if (await check()) return;
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  throw new Error(`timed out: ${description}`);
}

interface Sandbox {
  readonly id: string;
  readonly slug: string;
  readonly tenantId: string;
  readonly adminUserId: string;
}

function parentSlug(): string {
  return new URL(env.apiBase).pathname.split('/').filter(Boolean).pop() ?? '';
}

/** `value` with the parent's slug segment replaced by `slug`. */
function forSandbox(value: string, slug: string): string {
  const url = new URL(value);
  url.pathname = url.pathname.split('/').map((segment) => (segment === parentSlug() ? slug : segment)).join('/');
  return url.toString().replace(/\/+$/, '');
}

const b64url = (bytes: Buffer): string => bytes.toString('base64url');

async function row(request: APIRequestContext, id: string): Promise<Json> {
  const reply = await api(request, 'GET', `${SANDBOXES}/${id}`);
  expect(reply.status, show(reply)).toBe(200);
  return isRecord(reply.body.data) ? attrs(reply.body.data) : {};
}

async function settled(request: APIRequestContext, id: string, statuses: readonly string[]): Promise<Json> {
  const deadline = Date.now() + SETTLE_MS;
  let last = await row(request, id);
  while (!statuses.includes(String(last.status)) && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 1_000));
    last = await row(request, id);
  }
  expect(statuses, `status ${String(last.status)}`).toContain(String(last.status));
  return last;
}

async function ownEmail(request: APIRequestContext, client: Client = admin()): Promise<string> {
  const me = await api(request, 'GET', '/api/me', undefined, client);
  expect(me.status, show(me)).toBe(200);
  return String(isRecord(me.body.data) ? attrs(me.body.data).email : '');
}

/** Creates a sandbox (no copy unless asked) and waits until it is ACTIVE. */
async function sandbox(request: APIRequestContext, copyConfig = false): Promise<Sandbox> {
  const name = `acc-${Date.now().toString(36)}${randomBytes(2).toString('hex')}`;
  const created = await api(request, 'POST', SANDBOXES, { data: { type: 'sandboxes', attributes: { name, copyConfig } } });
  expect(created.status, show(created)).toBe(201);
  const id = String(isRecord(created.body.data) ? created.body.data.id : '');
  const active = await settled(request, id, ['ACTIVE']);
  return { id, slug: String(active.slug), tenantId: String(active.sandboxTenantId), adminUserId: String(active.adminUserId) };
}

async function archive(request: APIRequestContext, id: string): Promise<void> {
  const current = await settled(request, id, ['ACTIVE', 'FAILED', 'ARCHIVING', 'ARCHIVED']);
  if (current.status === 'ACTIVE' || current.status === 'FAILED') {
    const reply = await api(request, 'POST', `${SANDBOXES}/${id}/archives`, { data: { type: 'sandbox-archives', attributes: {} } });
    expect(reply.status, show(reply)).toBe(202);
  }
  await settled(request, id, ['ARCHIVED']);
}

/** Signs in to the sandbox's issuer with a code flow and PKCE; returns the access token. */
async function signInToSandbox(browser: Browser, slug: string, email: string, password: string): Promise<string> {
  const issuer = forSandbox(env.issuer, slug);
  const redirectUri = forSandbox(env.redirectUri, slug);
  const verifier = b64url(randomBytes(32));
  const query = new URLSearchParams({
    response_type: 'code', client_id: env.clientId, redirect_uri: redirectUri, scope: 'openid profile email',
    state: b64url(randomBytes(16)), nonce: b64url(randomBytes(16)),
    code_challenge: createHash('sha256').update(verifier).digest('base64url'), code_challenge_method: 'S256',
  });
  let page: Page = await browser.get(`${issuer}/oauth2/authorize?${query.toString()}`);
  for (let hop = 0; hop < 8 && page.location !== null && new URL(page.location).origin === new URL(issuer).origin; hop += 1) {
    page = await browser.get(page.location);
  }
  const form = formWith(page, 'password');
  expect(form, `the sandbox's sign-in form; got ${page.status}`).not.toBeNull();
  let current = await browser.postForm((form as Form).action, { ...(form as Form).hidden, username: email, password });
  let code: string | null = null;
  for (let hop = 0; hop < 8 && current.location !== null; hop += 1) {
    const target = new URL(current.location);
    if (`${target.origin}${target.pathname}` === redirectUri) {
      code = target.searchParams.get('code');
      break;
    }
    current = await browser.get(current.location);
  }
  expect(code, `no code; the post answered ${current.status}`).not.toBeNull();
  const answer = await browser.request.post(`${issuer}/oauth2/token`, {
    form: { grant_type: 'authorization_code', code: String(code), redirect_uri: redirectUri, client_id: env.clientId, code_verifier: verifier },
    headers: { Accept: 'application/json', Origin: appOrigin(redirectUri) }, failOnStatusCode: false,
  });
  expect(answer.status()).toBe(200);
  const token = String(((await answer.json()) as Json).access_token);
  registerRunSecret(token);
  return token;
}

test.describe('P6.03 sandbox admin', forSlice('p6/03'), () => {
  const made: string[] = [];
  const browsers: Browser[] = [];

  test.beforeEach(() => { needsMailpit(); });
  test.afterEach(async ({ request }) => {
    for (const b of browsers.splice(0)) await b.dispose();
    for (const id of made.splice(0)) await archive(request, id);
  });

  async function open(playwright: PlaywrightWorkerArgs['playwright']): Promise<Browser> {
    const b = await Browser.open(playwright);
    browsers.push(b);
    return b;
  }

  /** A new sandbox whose first admin claimed the mailed link: its slug, the admin's email and token. */
  async function signedIn(
    playwright: PlaywrightWorkerArgs['playwright'],
    request: APIRequestContext,
    copyConfig = false,
  ): Promise<{ box: Sandbox; email: string; client: Client }> {
    const email = await ownEmail(request);
    const before = await mailIds(email);
    const box = await sandbox(request, copyConfig);
    made.push(box.id);
    const mail = await nextLinkMail(email, before, 'claim', forSandbox(env.issuer, box.slug));
    const browser = await open(playwright);
    const password = newPassword();
    const done = await setPassword(browser, mail.link, password);
    expect(done.status).toBe(200);
    const token = await signInToSandbox(browser, box.slug, email, password);
    return { box, email, client: { base: forSandbox(env.apiBase, box.slug), token } };
  }

  test.describe('first sign-in', () => {
    test('the requester is invited to the sandbox', async ({ request }) => {
      const email = await ownEmail(request);
      const before = await mailIds(email);
      const box = await sandbox(request);
      made.push(box.id);
      const mail = await nextLinkMail(email, before, 'claim', forSandbox(env.issuer, box.slug));
      expect(mail.link.startsWith(`${forSandbox(env.issuer, box.slug)}/claim#`)).toBe(true);
    });

    test('the admin sets a password and signs in', async ({ playwright, request }) => {
      const { client, email } = await signedIn(playwright, request);
      expect(await ownEmail(request, client)).toBe(email);
    });

    test("the admin is the sandbox's only user", async ({ playwright, request }) => {
      const { client, email, box } = await signedIn(playwright, request, true);
      const users = await api(request, 'GET', '/api/users?page[size]=200', undefined, client);
      expect(users.status, show(users)).toBe(200);
      const internal = rows(users).filter((u) => attrs(u).userType === 'INTERNAL');
      expect(internal.map((u) => String(attrs(u).email))).toEqual([email]);
      expect(internal[0]?.id).toBe(wire('usr', box.adminUserId));
    });

    test('no record of the parent is in the sandbox', async ({ playwright, request }) => {
      const name = `acc_sbx_${Date.now().toString(36)}`;
      const collection = await withCollectionPrefix(name, (idPrefix) => api(request, 'POST', '/api/collections', { data: { type: 'collections', attributes: { name, displayName: name, idPrefix } } }));
      expect(collection.status, show(collection)).toBe(201);
      const collectionId = String(isRecord(collection.body.data) ? collection.body.data.id : '');
      let recordAccessGrant: string | undefined;
      try {
        recordAccessGrant = await grantOwnedRecordAccess((method, path, body) => api(request, method, path, body),
          settleFixture, sliceBuilt('p2/14'), { id: collectionId, name }, { canRead: true, canCreate: true });
        const record = await api(request, 'POST', `/api/${name}`, { data: { type: name, attributes: {} } });
        expect(record.status, show(record)).toBe(201);
        const { client } = await signedIn(playwright, request, true);
        const copied = await api(request, 'GET', `/api/${name}`, undefined, client);
        expect(copied.status, show(copied)).toBe(200);
        expect(rows(copied)).toEqual([]);
      } finally {
        try {
          if (recordAccessGrant !== undefined) await releaseOwnedRecordAccess(
            (method, path, body) => api(request, method, path, body), settleFixture, recordAccessGrant,
          );
        } finally {
          await api(request, 'DELETE', `/api/collections/${collectionId}?confirmDestructive=true`);
        }
      }
    });

    test('a credential exists without its secret', async ({ playwright, request }) => {
      const name = `acc-sbx-${Date.now().toString(36)}`;
      const credential = await api(request, 'POST', '/api/credentials', {
        data: {
          type: 'credentials',
          attributes: {
            name, credentialType: 'github-token', description: 'Sandbox acceptance',
            properties: { apiBaseUrl: 'https://api.github.com', repository: 'example/config' }, secret: { token: b64url(randomBytes(24)) },
          },
        },
      });
      test.skip(credential.status !== 201, `the parent's credential could not be made: ${show(credential)}`);
      const credentialId = String(isRecord(credential.body.data) ? credential.body.data.id : '');
      try {
        const { client } = await signedIn(playwright, request, true);
        const copied = await api(request, 'GET', `/api/credentials?filter[name]=${encodeURIComponent(name)}`, undefined, client);
        expect(copied.status, show(copied)).toBe(200);
        const [found] = rows(copied);
        expect(found, 'the credential is copied by name').toBeDefined();
        expect(attrs(found ?? {}).secretSet).toBe(false);
      } finally {
        await api(request, 'DELETE', `/api/credentials/${credentialId}`);
      }
    });

    test('a sandbox cannot create a sandbox', async ({ playwright, request }) => {
      const { client } = await signedIn(playwright, request);
      const nested = await api(request, 'POST', SANDBOXES, { data: { type: 'sandboxes', attributes: { name: 'nested' } } }, client);
      expect(nested.status, show(nested)).toBe(409);
      expect(codes(nested)).toContain('SANDBOX_OF_SANDBOX');
    });

    test('an archived sandbox stops answering', async ({ playwright, request }) => {
      const { client, box } = await signedIn(playwright, request);
      await archive(request, box.id);
      made.splice(made.indexOf(box.id), 1);
      const after = await api(request, 'GET', '/api/me', undefined, client);
      expect(after.status, show(after)).not.toBe(200);
    });

    test('a lost invitation is recovered by forgot password', async ({ playwright, request }) => {
      const email = await ownEmail(request);
      const box = await sandbox(request);
      made.push(box.id);
      const issuer = forSandbox(env.issuer, box.slug);
      await nextLinkMail(email, [], 'claim', issuer);
      const browser = await open(playwright);
      const before = await mailIds(email);
      const asked = await requestReset(browser, email, issuer);
      expect(asked.answer.status).toBe(200);
      expect(hasId(asked.answer, 'password-reset-sent'), 'the "Check your email" page').toBe(true);
      const mail = await nextLinkMail(email, before, 'claim', issuer);
      const password = newPassword();
      expect((await setPassword(browser, mail.link, password)).status).toBe(200);
      const token = await signInToSandbox(browser, box.slug, email, password);
      expect(await ownEmail(request, { base: forSandbox(env.apiBase, box.slug), token })).toBe(email);
    });

    test("the parent's sandbox row is not found from the sandbox", async ({ playwright, request }) => {
      const { client, box } = await signedIn(playwright, request);
      const read = await api(request, 'GET', `${SANDBOXES}/${box.id}`, undefined, client);
      expect(read.status, show(read)).toBe(404);
      const listed = await api(request, 'GET', SANDBOXES, undefined, client);
      expect(listed.status, show(listed)).toBe(200);
      expect(rows(listed).map((r) => r.id)).not.toContain(box.id);
    });
  });

  test.describe('refresh', () => {
    test('a sandbox change after the plan makes it stale', async ({ playwright, request }) => {
      const { client, box } = await signedIn(playwright, request, true);
      const plan = await api(request, 'POST', `${SANDBOXES}/${box.id}/refresh-plans`, { data: { type: 'sandbox-refresh-plans', attributes: {} } });
      expect(plan.status, show(plan)).toBe(200);
      const planned = isRecord(plan.body.data) ? attrs(plan.body.data) : {};
      const name = `acc_sbx_${Date.now().toString(36)}`;
      const local = await withCollectionPrefix(name, (idPrefix) => api(request, 'POST', '/api/collections', { data: { type: 'collections', attributes: { name, displayName: name, idPrefix } } }, client));
      expect(local.status, show(local)).toBe(201);
      const stale = await api(request, 'POST', `${SANDBOXES}/${box.id}/refreshes`, {
        data: {
          type: 'sandbox-refreshes',
          attributes: { planDigest: planned.digest, touchesAdministrators: planned.touchesAdministrators === true, allowDestructive: false },
        },
      });
      expect(stale.status, show(stale)).toBe(409);
      expect(codes(stale)).toContain('PLAN_STALE');
    });

    test('an excluded type is neither copied nor deleted', async ({ playwright, request }) => {
      const { client, box } = await signedIn(playwright, request, true);
      const method = await passwordMethod(request, client);
      const label = `Sandbox sign-in ${Date.now().toString(36)}`;
      const changed = await patchRow(request, 'auth-methods', String(method.id), { label }, client);
      expect(changed.status, show(changed)).toBe(200);
      const plan = await api(request, 'POST', `${SANDBOXES}/${box.id}/refresh-plans`, { data: { type: 'sandbox-refresh-plans', attributes: {} } });
      expect(plan.status, show(plan)).toBe(200);
      const planned = isRecord(plan.body.data) ? attrs(plan.body.data) : {};
      expect(planned.excludedTypes).toContain('auth-methods');
      const steps = Array.isArray(planned.steps) ? planned.steps.filter(isRecord) : [];
      expect(steps.filter((s) => s.type === 'auth-methods'), "the sandbox's own sign-in method is out of the plan").toEqual([]);
      const applied = await api(request, 'POST', `${SANDBOXES}/${box.id}/refreshes`, {
        data: {
          type: 'sandbox-refreshes',
          attributes: { planDigest: planned.digest, touchesAdministrators: planned.touchesAdministrators === true, allowDestructive: true },
        },
      });
      expect(applied.status, show(applied)).toBe(200);
      expect(attrs(await passwordMethod(request, client)).label).toBe(label);
    });

    test("a git-managed parent's mode is not copied", async ({ playwright, request }) => {
      const KEY = 'config.managed-by-git';
      const values = '/api/admin/setting-values';
      const set = await api(request, 'POST', values, { data: { type: 'setting-values', attributes: { key: KEY, scope: 'tenant', value: 'warn' } } });
      test.skip(set.status !== 201, `the parent's mode could not be set: ${show(set)}`);
      const valueId = String(isRecord(set.body.data) ? set.body.data.id : '');
      try {
        const { client, box } = await signedIn(playwright, request, true);
        const plan = await api(request, 'POST', `${SANDBOXES}/${box.id}/refresh-plans`, { data: { type: 'sandbox-refresh-plans', attributes: {} } });
        expect(plan.status, show(plan)).toBe(200);
        expect((isRecord(plan.body.data) ? attrs(plan.body.data) : {}).excludedSettings).toContain(KEY);
        const local = await api(request, 'GET', `${values}?filter[key]=${encodeURIComponent(KEY)}`, undefined, client);
        expect(local.status, show(local)).toBe(200);
        expect(rows(local).filter((r) => attrs(r).scope === 'tenant'), 'the sandbox has no tenant value of the mode').toEqual([]);
        const name = `acc_sbx_${Date.now().toString(36)}`;
        const direct = await withCollectionPrefix(name, (idPrefix) => api(request, 'POST', '/api/collections', { data: { type: 'collections', attributes: { name, displayName: name, idPrefix } } }, client));
        expect(direct.status, show(direct)).toBe(201);
      } finally {
        await api(request, 'DELETE', `${values}/${valueId}`);
      }
    });
  });
});
