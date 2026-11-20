/** Draft P2/17 eligibility: real API fixtures, no database-created credential bypass. */
import { expect, test, type APIRequestContext } from '@playwright/test';
import { adminForMutation, claimUser, createUser, isRecord, issuerOf, reach, setUserStatus, type ApiClient } from '../support/identity';
import { withAutoInvite } from '../support/invitation-fixtures';
import { forSlice } from '../support/slices';

async function command(request: APIRequestContext, api: ApiClient, name: string, userId: string) {
  const issuer = issuerOf(api);
  const response = await request.post(reach(`${issuer}/${name}`, issuer), {
    headers: { Authorization: `Bearer ${api.token}`, Accept: 'application/vnd.api+json', 'Content-Type': 'application/vnd.api+json' },
    data: { data: { type: name, attributes: { userId } } },
    maxRedirects: 0, failOnStatusCode: false,
  });
  const body: unknown = await response.json();
  expect(isRecord(body), 'command returns a JSON:API document').toBe(true);
  const document = isRecord(body) ? body : {};
  expect(document.data === undefined, 'refused eligibility never returns a delivery intent').toBe(true);
  const errors = Array.isArray(document.errors) ? document.errors.filter(isRecord) : [];
  expect(errors.length, 'refusal includes structured errors').toBeGreaterThan(0);
  return { status: response.status(), errors };
}

test.describe('P2.17 invitation and reset eligibility', forSlice('p2/17'), () => {
  for (const target of ['inactive', 'portal'] as const) {
    for (const name of ['user-invitations', 'admin-password-resets']) {
      test(`${name}: ${target} target is ineligible before credential checks`, async ({ request }) => {
        const api = adminForMutation();
        await withAutoInvite(request, api, false, async () => {
          const user = await createUser(request, api, 'Standard User', target === 'portal' ? { userType: 'PORTAL' } : {});
          try {
            if (target === 'inactive') expect((await setUserStatus(request, api, user.id, 'INACTIVE')).status).toBe(200);
            const answer = await command(request, api, name, user.id);
            if (target === 'portal' && name === 'user-invitations') {
              // spec p5/10 Portal invites: an ACTIVE PORTAL target is eligible for an invite; with
              // no magic-link method offered to it (none is, here) it answers 409.
              expect(answer.status, 'a portal invite needs a magic-link method').toBe(409);
              expect(answer.errors.map(error => error.code)).toContain('MAGIC_LINK_NOT_OFFERED');
              return;
            }
            expect(answer.status, 'ineligible identity is not a queued invite/reset or missing-credential conflict').toBe(400);
            expect(answer.errors.some(error => isRecord(error.source) && error.source.pointer === '/data/attributes/userId'),
              'eligibility error identifies target input').toBe(true);
          } finally { expect((await setUserStatus(request, api, user.id, 'INACTIVE')).status).toBe(200); }
        });
      });
    }
  }

  test('an eligible user without a credential cannot be reset', async ({ request }) => {
    const api = adminForMutation();
    await withAutoInvite(request, api, false, async () => {
      const user = await createUser(request, api);
      try {
        const answer = await command(request, api, 'admin-password-resets', user.id);
        expect(answer.status).toBe(409);
        expect(answer.errors.map(error => error.code)).toContain('CREDENTIAL_MISSING');
      } finally { expect((await setUserStatus(request, api, user.id, 'INACTIVE')).status).toBe(200); }
    });
  });

  test('an eligible user with an existing credential cannot receive a first-password invite', async ({ request, playwright }) => {
    const api = adminForMutation();
    await withAutoInvite(request, api, false, async () => {
      const user = await createUser(request, api);
      try {
        await claimUser(playwright, request, api, user.id);
        const answer = await command(request, api, 'user-invitations', user.id);
        expect(answer.status).toBe(409);
        expect(answer.errors.map(error => error.code)).toContain('CREDENTIAL_EXISTS');
      } finally { expect((await setUserStatus(request, api, user.id, 'INACTIVE')).status).toBe(200); }
    });
  });
});
