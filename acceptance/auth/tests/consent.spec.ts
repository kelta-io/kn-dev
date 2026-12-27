/**
 * P5.09 consent for third-party apps (kn-dev specs/p5/09-consent.md §6).
 *
 * Kelta Next only. Black-box through the edge: the `connected-apps` config type's `requireConsent`
 * (core's records API), the consent screen in tenant A's code flow, the token endpoint, and the
 * user's consents at kn-identity's `I/app-consents`. One worker runs the file in order
 * (playwright.config.ts). Each case creates its own apps and deletes them, which deletes their
 * consents (spec C12).
 */
import { storedId } from '../../support/wire';
import { expect, test } from '@playwright/test';
import {
  api,
  codeOf,
  env,
  expectError,
  identity,
  jsonApi,
  mintPat,
  needMutation,
  optional,
  reach,
  relatedId,
  resourceOf,
  show,
  until,
  authorize,
  newVerifier,
  answerConsent,
  type Resource,
} from '../support/issuer';
import { auditEntry, clientIdOf, codeAppKnown, deleteApp, grantsOf, patchApp, refusedSoon } from '../support/connected-apps';
import {
  consentApp,
  consentFor,
  consentsOf,
  flow,
  jar,
  listConsents,
  redeem,
  refresh,
  scopesOnPage,
  tokensFor,
  withdraw,
} from '../support/consent';
import { forSlice } from '../support/slices';

/** Apps a case made; `afterEach` deletes them. */
const made: Resource[] = [];

async function app(request: Parameters<typeof consentApp>[0], attributes: Parameters<typeof consentApp>[1] = {}): Promise<Resource> {
  const created = await consentApp(request, attributes);
  made.push(created);
  return created;
}

test.describe('P5.09 consent', forSlice('p5/09'), () => {
  test.beforeEach(() => needMutation());

  test.afterEach(async ({ request }) => {
    while (made.length > 0) await deleteApp(request, made.pop() ?? null);
  });

  // -------------------------------------------------------------------------------------------
  // The app's setting (C1, C2)
  // -------------------------------------------------------------------------------------------

  test('an app asks for consent by default', async ({ request }) => {
    const created = await app(request);
    expect(created.attributes.requireConsent).toBe(true);
  });

  test('turning requireConsent off needs a signed-in session', async ({ request }) => {
    const created = await app(request);
    const minted = await mintPat(request, env.adminToken);
    expect(minted.status, show(minted)).toBe(201);
    try {
      const pat = String(resourceOf(minted).attributes.token);
      const off = await api(request, pat, 'PATCH', `/api/connected-apps/${created.id}`, {
        data: { type: 'connected-apps', id: created.id, attributes: { requireConsent: false } },
      });
      expectError(off, 403, 'CONNECTED_APP_NEEDS_SESSION');
      const on = await api(request, pat, 'PATCH', `/api/connected-apps/${created.id}`, {
        data: { type: 'connected-apps', id: created.id, attributes: { requireConsent: true } },
      });
      expect(on.status, 'turning consent on narrows the app, so a PAT may').toBe(200);
    } finally {
      await api(request, env.adminToken, 'DELETE', `/api/me/tokens/${resourceOf(minted).id}`);
    }
    expect((await patchApp(request, created.id, { requireConsent: false })).status).toBe(200);
  });

  // -------------------------------------------------------------------------------------------
  // The consent screen (R1–R5, C3–C8)
  // -------------------------------------------------------------------------------------------

  test('an app that requires consent shows the consent screen before any code', async ({ request, playwright }) => {
    const created = await app(request, { displayName: 'Acme Reports', description: 'Monthly reports for your team' });
    const { outcome } = await flow(playwright, created, 'openid api', { consent: 'stop' });
    expect(outcome.callback, 'no redirect to the app before a decision').toBeNull();
    const page = outcome.consentPage;
    expect(page, 'the consent screen').not.toBeNull();
    expect(page?.status).toBe(200);
    expect(page?.html).toContain('Acme Reports');
    expect(page?.html).toContain('Monthly reports for your team');
    expect(page?.html).toContain(env.username);
    expect(page?.html).toContain('127.0.0.1');
    expect(scopesOnPage(page?.html ?? '').map((s) => s.scope).sort()).toEqual(['api', 'openid']);
    expect(scopesOnPage(page?.html ?? '').every((s) => s.isNew)).toBe(true);
    expect(page?.html).toMatch(/name="decision"[^>]*value="approve"|value="approve"[^>]*name="decision"/);
    expect(page?.html).toMatch(/name="decision"[^>]*value="deny"|value="deny"[^>]*name="decision"/);
  });

  test('the consent screen cannot be framed or cached and may post back to the app', async ({ request, playwright }) => {
    const created = await app(request);
    const { outcome } = await flow(playwright, created, 'openid', { consent: 'stop' });
    const headers = outcome.consentPage?.headers ?? {};
    const csp = headers['content-security-policy'] ?? '';
    expect(csp).toContain("frame-ancestors 'none'");
    expect(csp, 'the decision redirects to the app, so form-action names its origin').toMatch(/form-action [^;]*http:\/\/127\.0\.0\.1:53682/);
    expect(headers['cache-control'] ?? '').toContain('no-store');
    expect(headers['referrer-policy'] ?? '').toBe('no-referrer');
    expect(headers['x-content-type-options'] ?? '').toBe('nosniff');
  });

  test("the consent screen escapes the app's name", async ({ request, playwright }) => {
    const created = await app(request, { displayName: '<img src=x onerror=alert(1)>' });
    const { outcome } = await flow(playwright, created, 'openid', { consent: 'stop' });
    expect(outcome.consentPage?.html).not.toContain('<img src=x');
    expect(outcome.consentPage?.html).toContain('&lt;img');
  });

  test('approving issues the code and records the consent', async ({ request, playwright }) => {
    const created = await app(request);
    const { outcome, verifier } = await flow(playwright, created, 'openid api');
    expect(outcome.consentPage, 'the screen was shown').not.toBeNull();
    const answer = await redeem(request, created, codeOf(outcome), verifier);
    expect(answer.status, JSON.stringify(answer.json)).toBe(200);
    expect((await api(request, String(answer.json.access_token), 'GET', '/api/me')).status).toBe(200);
    const consent = await consentFor(request, created);
    expect(consent, 'the consent is listed').not.toBeNull();
    expect([...(consent?.attributes.scopes as string[])].sort()).toEqual(['api', 'openid']);
    expect(consent?.attributes.clientId).toBe(clientIdOf(created));
    expect(typeof consent?.attributes.grantedAt).toBe('string');
  });

  test('a later authorization within the consented scopes asks nothing', async ({ request, playwright }) => {
    const created = await app(request);
    await tokensFor(request, playwright, created, 'openid api');
    const again = await flow(playwright, created, 'openid');
    expect(again.outcome.consentPage, 'no screen for a subset').toBeNull();
    codeOf(again.outcome);
  });

  test('a wider scope asks again and marks only the new scope', async ({ request, playwright }) => {
    const created = await app(request);
    await tokensFor(request, playwright, created, 'openid');
    const wider = await flow(playwright, created, 'openid api', { consent: 'stop' });
    const listed = scopesOnPage(wider.outcome.consentPage?.html ?? '');
    expect(listed.find((s) => s.scope === 'api')?.isNew).toBe(true);
    expect(listed.find((s) => s.scope === 'openid')?.isNew).toBe(false);
    await tokensFor(request, playwright, created, 'openid api');
    const consent = await consentFor(request, created);
    expect([...(consent?.attributes.scopes as string[])].sort()).toEqual(['api', 'openid']);
  });

  test('denying answers access_denied and records nothing', async ({ request, playwright }) => {
    const created = await app(request);
    const { outcome } = await flow(playwright, created, 'openid api', { consent: 'deny' });
    expect(outcome.callback, 'the denial goes back to the app').not.toBeNull();
    expect(outcome.callback?.searchParams.get('error')).toBe('access_denied');
    expect(outcome.callback?.searchParams.get('code')).toBeNull();
    expect(outcome.callback?.searchParams.get('state')).not.toBeNull();
    expect(outcome.callback?.searchParams.get('iss')).toBe(env.issuer);
    expect(await consentFor(request, created)).toBeNull();
  });

  test('prompt=none without consent answers consent_required', async ({ request, playwright }) => {
    const created = await app(request);
    const context = await jar(playwright);
    try {
      // Sign in through this app's flow and deny: the jar keeps the session, and no consent exists.
      await flow(playwright, created, 'openid', { consent: 'deny', context });
      const silent = await flow(playwright, created, 'openid', { prompt: 'none', context });
      expect(silent.outcome.consentPage, 'prompt=none never shows a page').toBeNull();
      expect(silent.outcome.callback?.searchParams.get('error')).toBe('consent_required');
      expect(silent.outcome.callback?.searchParams.get('state')).not.toBeNull();
      expect(silent.outcome.callback?.searchParams.get('iss')).toBe(env.issuer);
      expect(silent.outcome.callback?.searchParams.get('code')).toBeNull();
    } finally {
      await context.dispose();
    }
  });

  test('prompt=consent asks even when consented', async ({ request, playwright }) => {
    const created = await app(request);
    await tokensFor(request, playwright, created, 'openid api');
    const asked = await flow(playwright, created, 'openid', { prompt: 'consent', consent: 'stop' });
    expect(asked.outcome.consentPage, 'the screen is shown again').not.toBeNull();
    expect(scopesOnPage(asked.outcome.consentPage?.html ?? '').find((s) => s.scope === 'openid')?.isNew).toBe(false);
  });

  test('an app with requireConsent false asks nothing', async ({ request, playwright }) => {
    const created = await app(request, { requireConsent: false });
    const { outcome } = await flow(playwright, created, 'openid api', { consent: 'stop' });
    expect(outcome.consentPage).toBeNull();
    codeOf(outcome);
    expect(await consentFor(request, created)).toBeNull();
  });

  test('a public app with a loopback redirect asks every time', async ({ request, playwright }) => {
    const created = await app(request, { clientType: 'public' });
    await tokensFor(request, playwright, created, 'openid api');
    const again = await flow(playwright, created, 'openid', { consent: 'stop' });
    expect(again.outcome.consentPage, 'a loopback client cannot prove who it is').not.toBeNull();
    expect(scopesOnPage(again.outcome.consentPage?.html ?? '').find((s) => s.scope === 'openid')?.isNew).toBe(false);
  });

  test('a cross-site decision is refused', async ({ request, playwright }) => {
    const created = await app(request);
    const context = await jar(playwright);
    try {
      const { outcome } = await flow(playwright, created, 'openid', { consent: 'stop', context });
      const form = outcome.consentPage?.form ?? { action: '', hidden: {} };
      for (const site of ['cross-site', 'same-site'] as const) {
        const posted = await answerConsent(context, form, 'approve', env.issuer, site);
        expect(posted.status(), site).toBe(400);
        expect(posted.headers().location ?? '').not.toContain('code=');
      }
      const own = await answerConsent(context, form, 'approve');
      expect(own.headers().location ?? '', 'the refused posts left the request for its own page').toContain('code=');
    } finally {
      await context.dispose();
    }
  });

  test('a platform client never asks', async ({ playwright }) => {
    const clientId = optional('OIDC_CLIENT_ID');
    const redirectUri = optional('OIDC_REDIRECT_URI');
    test.skip(clientId === null || redirectUri === null, 'needs OIDC_CLIENT_ID and OIDC_REDIRECT_URI');
    const outcome = await authorize(playwright, {
      clientId: clientId as string,
      redirectUri: redirectUri as string,
      scope: 'openid',
      verifier: newVerifier(),
      consent: 'stop',
    });
    expect(outcome.consentPage).toBeNull();
    expect(outcome.callback?.searchParams.get('code')).not.toBeNull();
  });

  test('a consent request is bound to its browser', async ({ request, playwright }) => {
    const created = await app(request);
    const first = await jar(playwright);
    const other = await jar(playwright);
    try {
      const { outcome } = await flow(playwright, created, 'openid', { consent: 'stop', context: first });
      const page = outcome.consentPage;
      expect(page).not.toBeNull();
      const seen = await other.get(page?.url ?? '', { headers: { Accept: 'text/html' }, maxRedirects: 0, failOnStatusCode: false });
      expect(seen.status(), 'another browser gets no consent form').toBe(400);
      const posted = await answerConsent(other, page?.form ?? { action: '', hidden: {} }, 'approve');
      expect(posted.status()).toBe(400);
      expect(posted.headers().location ?? '').not.toContain('code=');
      expect(await consentFor(request, created), 'nothing was recorded').toBeNull();
    } finally {
      await first.dispose();
      await other.dispose();
    }
  });

  test('a consent request is answered once', async ({ request, playwright }) => {
    const created = await app(request);
    const context = await jar(playwright);
    try {
      const { outcome } = await flow(playwright, created, 'openid', { consent: 'stop', context });
      const form = outcome.consentPage?.form ?? { action: '', hidden: {} };
      const once = await answerConsent(context, form, 'approve');
      expect(once.status()).toBe(303);
      expect(once.headers().location ?? '').toContain('code=');
      const twice = await answerConsent(context, form, 'approve');
      expect(twice.headers().location ?? '', 'the second answer issues no code').not.toContain('code=');
    } finally {
      await context.dispose();
    }
  });

  // -------------------------------------------------------------------------------------------
  // Consent at the token endpoint (C9)
  // -------------------------------------------------------------------------------------------

  test('a code issued before a withdrawal is refused after it', async ({ request, playwright }) => {
    const created = await app(request);
    await tokensFor(request, playwright, created, 'openid api');
    const { outcome, verifier } = await flow(playwright, created, 'openid api');
    const code = codeOf(outcome);
    const consent = await consentFor(request, created);
    expect((await withdraw(request, String(consent?.id))).status).toBe(204);
    const answer = await redeem(request, created, code, verifier);
    expect(answer.status).toBe(400);
    expect(answer.json.error).toBe('invalid_grant');
  });

  test('turning requireConsent on refuses a refresh without consent', async ({ request, playwright }) => {
    const created = await app(request, { requireConsent: false });
    const tokens = await tokensFor(request, playwright, created, 'openid api');
    expect((await patchApp(request, created.id, { requireConsent: true })).status).toBe(200);
    await codeAppKnown(request, created);
    // Wait until kn-identity knows the change (spec p5/08 C9): the flow then shows the page.
    const asked = await until(
      () => flow(playwright, created, 'openid', { consent: 'stop' }),
      (f) => f.outcome.consentPage !== null,
      15_000,
    );
    expect(asked.outcome.consentPage, 'the app asks now').not.toBeNull();
    const refreshed = await refresh(request, created, tokens.refresh);
    expect(refreshed.json.error, JSON.stringify(refreshed.json)).toBe('invalid_grant');
    const grants = await grantsOf(request, created);
    expect(grants.map((g) => g.attributes.revokeReason)).toContain('consent-missing');
  });

  // -------------------------------------------------------------------------------------------
  // The user's consents (C10–C12)
  // -------------------------------------------------------------------------------------------

  test("withdrawing a consent ends that app's tokens and asks again", async ({ request, playwright }) => {
    const created = await app(request);
    const tokens = await tokensFor(request, playwright, created, 'openid api');
    expect((await api(request, tokens.access, 'GET', '/api/me')).status).toBe(200);
    const consent = await consentFor(request, created);
    expect(consent).not.toBeNull();
    expect((await withdraw(request, String(consent?.id))).status).toBe(204);
    expect(await refusedSoon(request, tokens.access)).toBe(401);
    const refreshed = await refresh(request, created, tokens.refresh);
    expect(refreshed.status).toBe(400);
    expect(refreshed.json.error).toBe('invalid_grant');
    expect(await consentFor(request, created)).toBeNull();
    const again = await flow(playwright, created, 'openid', { consent: 'stop' });
    expect(again.outcome.consentPage, 'asked again').not.toBeNull();
    expect((await withdraw(request, String(consent?.id))).status, 'a withdrawn consent is gone').toBe(404);
  });

  test("withdrawing one app's consent leaves another app's tokens", async ({ request, playwright }) => {
    const first = await app(request);
    const second = await app(request);
    const kept = await tokensFor(request, playwright, second, 'openid api');
    await tokensFor(request, playwright, first, 'openid api');
    const consent = await consentFor(request, first);
    expect((await withdraw(request, String(consent?.id))).status).toBe(204);
    expect((await api(request, kept.access, 'GET', '/api/me')).status).toBe(200);
    expect((await refresh(request, second, kept.refresh)).status).toBe(200);
    expect(await consentFor(request, second)).not.toBeNull();
  });

  test('a user lists only their own consents', async ({ request, playwright }) => {
    test.skip(env.memberToken === null, 'needs MEMBER_TOKEN');
    const created = await app(request);
    await tokensFor(request, playwright, created, 'openid');
    const mine = await consentFor(request, created);
    expect(mine).not.toBeNull();
    const theirs = await consentsOf(request, env.memberToken as string);
    expect(theirs.map((c) => c.id)).not.toContain(mine?.id);
    expect((await identity(request, env.memberToken as string, 'GET', `/app-consents/${mine?.id}`)).status).toBe(404);
    expect((await withdraw(request, String(mine?.id), env.memberToken as string)).status).toBe(404);
    expect(await consentFor(request, created), 'still there').not.toBeNull();
  });

  test('a PAT or an app token cannot list or withdraw consents', async ({ request, playwright }) => {
    const created = await app(request);
    const tokens = await tokensFor(request, playwright, created, 'openid api');
    const consent = await consentFor(request, created);
    expect((await listConsents(request, tokens.access)).status, 'an app token').toBe(403);
    expect((await withdraw(request, String(consent?.id), tokens.access)).status).toBe(403);
    const minted = await mintPat(request, env.adminToken);
    expect(minted.status, show(minted)).toBe(201);
    try {
      const pat = String(resourceOf(minted).attributes.token);
      expect((await listConsents(request, pat)).status, 'a PAT').toBe(403);
      expect((await withdraw(request, String(consent?.id), pat)).status).toBe(403);
    } finally {
      await api(request, env.adminToken, 'DELETE', `/api/me/tokens/${resourceOf(minted).id}`);
    }
    expect(await consentFor(request, created)).not.toBeNull();
  });

  test('another tenant cannot see or withdraw a consent', async ({ request, playwright }) => {
    const issuerB = env.tenantBIssuer;
    const tokenB = env.tenantBToken;
    test.skip(issuerB === null || tokenB === null, 'needs TENANT_B_ISSUER and TENANT_B_TOKEN');
    const created = await app(request);
    await tokensFor(request, playwright, created, 'openid');
    const consent = await consentFor(request, created);
    const url = reach(`${issuerB}/app-consents/${consent?.id}`, issuerB as string);
    expect((await jsonApi(request, url, tokenB as string, 'GET')).status).toBe(404);
    expect((await jsonApi(request, url, tokenB as string, 'DELETE')).status).toBe(404);
    expect(await consentFor(request, created)).not.toBeNull();
  });

  test('deactivating and reactivating an app asks every user again', async ({ request, playwright }) => {
    const created = await app(request);
    await tokensFor(request, playwright, created, 'openid');
    expect(await consentFor(request, created)).not.toBeNull();
    expect((await patchApp(request, created.id, { active: false })).status).toBe(200);
    expect((await patchApp(request, created.id, { active: true })).status).toBe(200);
    await codeAppKnown(request, created);
    const gone = await until(() => consentFor(request, created), (c) => c === null, 15_000);
    expect(gone, 'the consent is gone').toBeNull();
    const again = await flow(playwright, created, 'openid', { consent: 'stop' });
    expect(again.outcome.consentPage, 'asked again').not.toBeNull();
  });

  test('a consent links its app', async ({ request, playwright }) => {
    const created = await app(request, { displayName: 'Linked App' });
    await tokensFor(request, playwright, created, 'openid');
    const consent = await consentFor(request, created);
    expect(relatedId(consent as Resource, 'connectedApp')).toBe(storedId('coa', created.id));
    expect(consent?.attributes.appName).toBe('Linked App');
    expect(consent?.type).toBe('app-consents');
  });

  // -------------------------------------------------------------------------------------------
  // Audit (C13)
  // -------------------------------------------------------------------------------------------

  test('decisions and withdrawals are audited', async ({ request, playwright }) => {
    const created = await app(request);
    await flow(playwright, created, 'openid', { consent: 'deny' });
    await tokensFor(request, playwright, created, 'openid api');
    const consent = await consentFor(request, created);
    expect((await withdraw(request, String(consent?.id))).status).toBe(204);
    for (const eventType of ['consent.denied', 'consent.granted', 'consent.withdrawn']) {
      const entry = await auditEntry(request, eventType, created.id);
      expect(entry, `${eventType} for the app`).not.toBeNull();
    }
    const granted = await auditEntry(request, 'consent.granted', created.id);
    expect(granted?.attributes.details).toMatchObject({ clientId: clientIdOf(created) });
  });
});
