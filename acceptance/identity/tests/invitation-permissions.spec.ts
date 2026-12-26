/** P2/17 proposed authorization boundaries. Not run against an implemented slice. */
import { expect, test, type APIRequestContext } from '@playwright/test';
import { randomUUID } from 'node:crypto';
import {
  adminForMutation, Browser, call, createUser, identityOf, isRecord, issuerOf, newUser, platform, reach,
  setUserStatus, signIn, type ApiClient,
} from '../support/sessions';
import { withAutoInvite } from '../support/invitation-fixtures';
import { forSlice } from '../support/slices';
import { invitationMailIds } from '../support/invitation-mail';
import { awaitPatSuppressedCreation } from '../support/invitation-work';
import { registerRunSecret } from '../support/run-secrets';
import { wire } from '../../support/wire';

const commands = ['user-invitations', 'admin-password-resets'] as const;
async function invoke(request: APIRequestContext, api: ApiClient, command: string, attributes: Record<string, string>) {
  const issuer = issuerOf(api);
  return request.post(reach(`${issuer}/${command}`, issuer), {
    headers: { Authorization: `Bearer ${api.token}`, Accept: 'application/vnd.api+json', 'Content-Type': 'application/vnd.api+json' },
    data: { data: { type: command, attributes } },
    maxRedirects: 0, failOnStatusCode: false,
  });
}

test.describe('P2.17 explicit management permission and tenant boundary', forSlice('p2/17'), () => {
  for (const command of commands) {
    test(`${command}: tenant manager cannot select another tenant even for an unknown user`, async ({ request }) => {
      const api = adminForMutation();
      if (!api.token) throw new Error('tenant manager fixture requires an access token');
      const own = await identityOf(request, api.token);
      if (!own.tenantId) throw new Error('tenant manager fixture must name its tenant');
      const first = wire('tnt', '00000000-0000-7000-8000-000000000001');
      const otherTenant = own.tenantId === first ? wire('tnt', '00000000-0000-7000-8000-000000000002') : first;
      const answer = await invoke(request, api, command, { userId: wire('usr', randomUUID()), tenantId: otherTenant });
      expect(answer.status(), 'cross-tenant permission is checked before target tenant/user existence').toBe(403);
    });
  }

  test('a signed-in member without MANAGE_USERS cannot invite or reset even their own account', async ({ request, playwright }) => {
    const admin = adminForMutation();
    await withAutoInvite(request, admin, false, async () => {
      const user = await newUser(playwright, request, admin);
      let browser: Browser | undefined;
      try {
        browser = await Browser.open(playwright, issuerOf(admin));
        const tokens = await signIn(browser, {}, { username: user.email, password: user.password });
        const member = { ...admin, token: tokens.accessToken, label: 'ordinary invitation test member' };
        const permissions = await call(request, member, 'GET', '/api/me/permissions');
        expect(permissions.status, 'verify actual member permissions').toBe(200);
        const data = isRecord(permissions.body.data) ? permissions.body.data : {};
        const attrs = isRecord(data.attributes) ? data.attributes : {};
        const system = isRecord(attrs.systemPermissions) ? attrs.systemPermissions : {};
        expect(system.MANAGE_USERS, 'fixture must lack the management permission').toBe(false);
        expect(system.MANAGE_TENANTS, 'fixture must not be a platform administrator').toBe(false);
        for (const command of commands) {
          const answer = await invoke(request, member, command, { userId: user.id });
          expect(answer.status(), 'a valid login and self target do not grant management authority').toBe(403);
        }
      } finally {
        const cleanup = await Promise.allSettled([
          browser?.dispose() ?? Promise.resolve(),
          setUserStatus(request, admin, user.id, 'INACTIVE').then(result => {
            expect(result.status, 'deactivate owned permission test user').toBe(200);
          }),
        ]);
        expect(cleanup.every(result => result.status === 'fulfilled'), 'all owned fixture cleanup succeeds').toBe(true);
      }
    });
  });
  test('a valid administrator PAT cannot issue invitation or reset credentials', async ({ request }) => {
    const admin = adminForMutation();
    const name = `p2-17-no-credential-${randomUUID()}`;
    let id: string | undefined;
    try {
      const minted = await call(request, admin, 'POST', '/api/me/tokens', {
        data: { type: 'personal-access-tokens', attributes: {
          name, expiresAt: new Date(Date.now() + 3600_000).toISOString(),
        } },
      });
      const data = isRecord(minted.body.data) ? minted.body.data : {};
      if (typeof data.id === 'string') id = data.id;
      expect(minted.status, 'OIDC administrator can mint its owned PAT fixture').toBe(201);
      const attrs = isRecord(data.attributes) ? data.attributes : {};
      if (typeof attrs.token !== 'string') throw new Error('PAT fixture response omitted the secret credential');
      registerRunSecret(attrs.token);
      const pat = { ...admin, token: attrs.token, label: 'administrator PAT fixture' };
      const permissions = await call(request, pat, 'GET', '/api/me/permissions');
      expect(permissions.status, 'PAT is valid for ordinary authenticated API access').toBe(200);
      const principal = isRecord(permissions.body.data) ? permissions.body.data : {};
      const attributes = isRecord(principal.attributes) ? principal.attributes : {};
      const system = isRecord(attributes.systemPermissions) ? attributes.systemPermissions : {};
      expect(system.MANAGE_USERS, 'PAT owner really holds management authority').toBe(true);
      for (const command of commands) {
        expect((await invoke(request, pat, command, { userId: wire('usr', randomUUID()) })).status(),
          'PAT credential-issuance prohibition applies before target lookup').toBe(403);
      }
    } finally {
      // Retain an owned-name fallback if a malformed mint result omits its resource id.
      if (!id) {
        const listed = await call(request, admin, 'GET', '/api/me/tokens');
        expect(listed.status, 'find owned PAT fixture for cleanup').toBe(200);
        const rows = Array.isArray(listed.body.data) ? listed.body.data.filter(isRecord) : [];
        const owned = rows.filter(row => isRecord(row.attributes) && row.attributes.name === name);
        expect(owned.length, 'owned PAT name is unique').toBeLessThanOrEqual(1);
        if (owned.length && typeof owned[0].id === 'string') id = owned[0].id;
      }
      if (id) expect((await call(request, admin, 'DELETE', `/api/me/tokens/${id}`)).status,
        'revoke owned PAT fixture').toBe(204);
    }
  });

  test('PAT user creation cannot indirectly mint a credential even when automatic invitation is enabled', async ({ request }) => {
    const admin = adminForMutation();
    if (!admin.token) throw new Error('PAT creation regression requires an OIDC administrator');
    const own = await identityOf(request, admin.token);
    if (!own.tenantId) throw new Error('PAT creation regression requires its target tenant');
    const tenantId = own.tenantId;
    const name = `p2-17-no-auto-credential-${randomUUID()}`;
    let patId: string | undefined;
    let userId: string | undefined;
    try {
      const minted = await call(request, admin, 'POST', '/api/me/tokens', {
        data: { type: 'personal-access-tokens', attributes: { name, expiresAt: new Date(Date.now() + 3600_000).toISOString() } },
      });
      const data = isRecord(minted.body.data) ? minted.body.data : {};
      if (typeof data.id === 'string') patId = data.id;
      expect(minted.status, 'OIDC administrator mints only its owned PAT fixture').toBe(201);
      const attrs = isRecord(data.attributes) ? data.attributes : {};
      if (typeof attrs.token !== 'string') throw new Error('PAT creation fixture omitted its secret credential');
      registerRunSecret(attrs.token);
      const pat = { ...admin, token: attrs.token, label: 'PAT automatic invitation boundary' };
      const permissions = await call(request, pat, 'GET', '/api/me/permissions');
      expect(permissions.status, 'PAT still permits ordinary API use').toBe(200);
      const principal = isRecord(permissions.body.data) ? permissions.body.data : {};
      const authority = isRecord(principal.attributes) && isRecord(principal.attributes.systemPermissions)
        ? principal.attributes.systemPermissions : {};
      expect(authority.MANAGE_USERS, 'creation is genuinely authorized before checking its credential side effect').toBe(true);
      await withAutoInvite(request, admin, true, async () => {
        const user = await createUser(request, pat);
        userId = user.id;
        // An OIDC observer reads the exact canonical work; PAT possession is not a progress capability.
        await awaitPatSuppressedCreation(request, admin, user, tenantId);
        expect((await invitationMailIds(user.email)).length, 'terminal PAT suppression produces no credential mail').toBe(0);
      });
    } finally {
      const cleanup = await Promise.allSettled([
        (async () => { if (userId) expect((await setUserStatus(request, admin, userId, 'INACTIVE')).status, 'deactivate only the owned created user').toBe(200); })(),
        (async () => {
          if (!patId) {
            const listed = await call(request, admin, 'GET', '/api/me/tokens');
            expect(listed.status, 'recover only the owned PAT fixture').toBe(200);
            const rows = Array.isArray(listed.body.data) ? listed.body.data.filter(isRecord) : [];
            const owned = rows.filter(row => isRecord(row.attributes) && row.attributes.name === name);
            expect(owned.length, 'owned PAT name is unique').toBeLessThanOrEqual(1);
            if (typeof owned[0]?.id === 'string') patId = owned[0].id;
          }
          if (patId) expect((await call(request, admin, 'DELETE', `/api/me/tokens/${patId}`)).status, 'revoke owned PAT fixture').toBe(204);
        })(),
      ]);
      expect(cleanup.every(result => result.status === 'fulfilled'), 'all owned PAT creation fixtures are cleaned').toBe(true);
    }
  });

  test('tenant management authority cannot issue credentials for a current platform grant holder', async ({ request }) => {
    const admin = adminForMutation();
    if (!admin.token || !platform?.token) throw new Error('P2/17 grant-holder case requires tenant manager and platform operator fixtures');
    const operator = platform;
    const own = await identityOf(request, admin.token);
    if (!own.tenantId) throw new Error('tenant manager fixture must have a tenant');
    expect(own.attributes.platformAdmin, 'caller is a tenant manager without the stronger platform grant').toBe(false);
    const tenantId = own.tenantId;
    await withAutoInvite(request, admin, false, async () => {
      const user = await createUser(request, admin);
      let grantId: string | undefined;
      try {
        const granted = await call(request, operator, 'POST', '/api/admin/platform-admins', {
          data: { type: 'platform-admins', attributes: { granteeTenantId: tenantId, granteeUserId: user.id } },
        });
        const data = isRecord(granted.body.data) ? granted.body.data : {};
        if (typeof data.id === 'string') grantId = data.id;
        expect(granted.status, 'operator creates the owned target protection fixture').toBe(201);
        expect(typeof grantId, 'committed grant has a stable cleanup identity').toBe('string');
        for (const name of commands) {
          const denied = await invoke(request, admin, name, { userId: user.id });
          expect(denied.status(), 'stronger target protection precedes missing-credential or invitation handling').toBe(403);
          const body: unknown = await denied.json();
          expect(isRecord(body) && body.data === undefined, 'refusal must not queue or expose an intent').toBe(true);
        }
      } finally {
        // The list is unpaged by the existing platform-admin contract. Recover our unique
        // target grant even if a malformed/ambiguous create response omitted the id.
        if (!grantId) {
          const listed = await call(request, operator, 'GET', '/api/admin/platform-admins');
          expect(listed.status, 'recover only the owned target grant').toBe(200);
          const rows = Array.isArray(listed.body.data) ? listed.body.data.filter(isRecord) : [];
          const owned = rows.filter(row => isRecord(row.attributes) &&
            row.attributes.granteeTenantId === tenantId && row.attributes.granteeUserId === user.id);
          expect(owned.length, 'at most one active grant for the unique owned user').toBeLessThanOrEqual(1);
          if (owned[0] && typeof owned[0].id === 'string') grantId = owned[0].id;
        }
        if (grantId) expect((await call(request, operator, 'DELETE', `/api/admin/platform-admins/${grantId}`)).status,
          'revoke the owned elevated grant before ordinary user cleanup').toBe(204);
        expect((await setUserStatus(request, admin, user.id, 'INACTIVE')).status).toBe(200);
      }
    });
  });

});
