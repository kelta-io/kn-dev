/** P2/17 proposed authorization boundaries. Not run against an implemented slice. */
import { expect, test, type APIRequestContext } from '@playwright/test';
import { randomUUID } from 'node:crypto';
import {
  adminForMutation, Browser, call, identityOf, isRecord, issuerOf, newUser, reach,
  setUserStatus, signIn, type ApiClient,
} from '../support/sessions';
import { withAutoInvite } from '../support/invitation-fixtures';
import { forSlice } from '../support/slices';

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
      const first = '00000000-0000-7000-8000-000000000001';
      const otherTenant = own.tenantId === first ? '00000000-0000-7000-8000-000000000002' : first;
      const answer = await invoke(request, api, command, { userId: randomUUID(), tenantId: otherTenant });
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
});
