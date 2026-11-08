/**
 * P1.06 — users: the write rules of the `users` kernel collection (spec:
 * kn-dev/specs/p1/06-tenants-users-me.md, R12–R18, R21, C12–C16, C19, C23; reviewed
 * 2026-11-01).
 *
 * Kelta Next suite. Status: not yet run; every case waits for
 * 06 / 08 / 09a / 10 (gateOnTenancySlices). Environment: see ../support/tenancy.ts.
 *
 * Every case makes its own users in tenant A with unique `example.com` emails and deactivates
 * them at the end: Kelta Next has no user delete (spec C12). The grant-holder case (C23) also
 * needs ALLOW_MUTATION=1 and PLATFORM_TOKEN: it grants a fresh tenant A user the platform-admin
 * grant and revokes it at the end.
 */
import { test, expect, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';
import { credentialText, credentialRequest } from '../../support/credential-results';
import {
  gateOnTenancySlices,
  ALLOW_MUTATION,
  WAITS,
  admin,
  call,
  claimUser,
  type Client,
  createUser,
  deactivateUser,
  eventually,
  expectDetail,
  expectError,
  grantPlatformAdmin,
  identityOf,
  member,
  need,
  needIssuerBase,
  ownTenantId,
  platform,
  profileId,
  resourceOf,
  revokePlatformAdmin,
  runsWhen,
  slicesBuilt,
  token,
  uniqueEmail,
} from '../support/tenancy';

gateOnTenancySlices();

const made: string[] = [];

async function newUser(request: APIRequestContext, attributes: Record<string, unknown> = {}): Promise<string> {
  const id = await createUser(request, { email: uniqueEmail(), ...attributes });
  made.push(id);
  return id;
}

/**
 * A fresh tenant A Standard User that signed in (claim link, then direct login), for a case that
 * must end the user's grants: the shared MEMBER_TOKEN user stays signed in for the other files.
 */
async function signedInUser(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
): Promise<{ id: string; client: Client }> {
  const standard = await profileId(request, admin, 'Standard User');
  const id = await newUser(request, { profileId: standard });
  const email = String((await readUser(request, id)).email);
  const claimed = await claimUser(playwright, request, admin, id);
  expect(claimed.status, 'the claim post').toBe(200);
  const slug = new URL(admin.base).pathname.split('/').filter((segment) => segment !== '').at(-1) ?? '';
  const url = `${needIssuerBase()}/${slug}/auth/direct-login`;
  const login = await credentialRequest(url, () => request.post(url, {
    data: { username: email, password: claimed.password },
    failOnStatusCode: false,
  }), 'POST');
  expect(login.status(), 'direct login of the new user').toBe(200);
  const tokens = JSON.parse(await credentialText(login)) as Record<string, unknown>;
  return { id, client: { label: 'a new user', base: admin.base, token: String(tokens.access_token) } };
}

async function readUser(request: APIRequestContext, id: string): Promise<Record<string, unknown>> {
  const result = await call(request, admin, 'GET', `/api/users/${id}`);
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  return resourceOf(result).attributes;
}

/** A users PATCH body; a `profileId` goes in as the relationship (spec p2/40 D6). */
function patch(id: string, attributes: Record<string, unknown>) {
  const { profileId: profile, ...rest } = attributes;
  if (profile === undefined) {
    return { data: { type: 'users', id, attributes: rest } };
  }
  return { data: { type: 'users', id, attributes: rest, relationships: { profileId: { data: { type: 'profiles', id: String(profile) } } } } };
}

test.afterAll(async ({ request }) => {
  for (const id of made) {
    await deactivateUser(request, id);
  }
});

test.describe('users', () => {
  test('create trims and lower-cases the email', async ({ request }) => {
    // spec R12
    const email = uniqueEmail();
    const id = await newUser(request, { email: `  ${email.toUpperCase()}  ` });
    expect((await readUser(request, id)).email).toBe(email);
  });

  test('an update lower-cases the email', async ({ request }) => {
    // spec R12: on update too, and trimmed
    const id = await newUser(request);
    const email = uniqueEmail();
    const result = await call(request, admin, 'PATCH', `/api/users/${id}`, patch(id, { email: ` ${email.toUpperCase()} ` }));
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    expect((await readUser(request, id)).email).toBe(email);
  });

  test('an email outside the pattern is refused', async ({ request }) => {
    // spec R12, C13: the field's validation.pattern, generic `pattern` error
    for (const email of ['no-at-sign', 'a@b', 'a b@example.com', '@example.com']) {
      const result = await call(request, admin, 'POST', '/api/users', { data: { type: 'users', attributes: { email } } });
      expectError(result, 400, 'pattern', 'email');
    }
  });

  test('a duplicate email is refused, whatever its case', async ({ request }) => {
    // spec R13, C13: `400` `unique`, after normalization
    const email = uniqueEmail();
    await newUser(request, { email });
    const result = await call(request, admin, 'POST', '/api/users', {
      data: { type: 'users', attributes: { email: email.toUpperCase() } },
    });
    expectError(result, 400, 'unique', 'email');
  });

  test('a duplicate username is refused', async ({ request }) => {
    // spec C14: unique per tenant, ignoring case
    const username = `acc-p106-${token()}`;
    await newUser(request, { username });
    const result = await call(request, admin, 'POST', '/api/users', {
      data: { type: 'users', attributes: { email: uniqueEmail(), username: username.toUpperCase() } },
    });
    expectError(result, 400, 'unique', 'username');
  });

  test("a username equal to another user's email is refused", async ({ request }) => {
    // spec C14: a login name resolves to at most one user
    const email = uniqueEmail();
    await newUser(request, { email });
    const result = await call(request, admin, 'POST', '/api/users', {
      data: { type: 'users', attributes: { email: uniqueEmail(), username: email } },
    });
    expectError(result, 400, 'unique', 'username');
  });

  test("an email equal to another user's username is refused", async ({ request }) => {
    // spec C14 (review finding 19): the conflict is checked in both directions, ignoring case
    const username = `acc-p106-${token()}@example.com`;
    await newUser(request, { username });
    const result = await call(request, admin, 'POST', '/api/users', {
      data: { type: 'users', attributes: { email: username.toUpperCase() } },
    });
    expectError(result, 400, 'unique', 'email');
  });

  test('a username outside the pattern is refused', async ({ request }) => {
    // spec C14 (review finding 19): ASCII only, so ignoring case means the same everywhere
    for (const username of [`jörg-${token()}`, `a b-${token()}`, `ǅ-${token()}`]) {
      const result = await call(request, admin, 'POST', '/api/users', {
        data: { type: 'users', attributes: { email: uniqueEmail(), username } },
      });
      expectError(result, 400, 'pattern', 'username');
    }
  });

  test('defaults fill a new user', async ({ request }) => {
    // spec R14: kernel defaults; locale and timezone from spec 04's seeded settings
    const user = await readUser(request, await newUser(request));
    expect(user).toMatchObject({ status: 'ACTIVE', userType: 'INTERNAL', loginCount: 0, mfaEnabled: false });
    expect(user.locale).toBe('en_US');
    expect(user.timezone).toBe('UTC');
  });

  test('userType cannot change', async ({ request }) => {
    // spec R16 (spec 03 R7)
    const id = await newUser(request);
    expectError(await call(request, admin, 'PATCH', `/api/users/${id}`, patch(id, { userType: 'PORTAL' })), 400, 'immutable', 'userType');
  });

  test('login fields are system-maintained', async ({ request }) => {
    // spec C15
    const id = await newUser(request);
    for (const [field, value] of [
      ['loginCount', 7],
      ['lastLoginAt', '2026-01-01T00:00:00Z'],
      ['mfaEnabled', true],
    ] as const) {
      expectError(
        await call(request, admin, 'PATCH', `/api/users/${id}`, patch(id, { [field]: value })),
        400,
        'systemMaintained',
        field,
      );
    }
  });

  test('ANONYMIZED cannot be set through the API', async ({ request }) => {
    // spec R18
    const id = await newUser(request);
    expectError(await call(request, admin, 'PATCH', `/api/users/${id}`, patch(id, { status: 'ANONYMIZED' })), 409, 'USER_ANONYMIZED');
    expect((await readUser(request, id)).status).toBe('ACTIVE');
  });

  test('SERVICE cannot be created through the API', async ({ request }) => {
    // spec R21: the userType enum is INTERNAL/PORTAL
    const result = await call(request, admin, 'POST', '/api/users', {
      data: { type: 'users', attributes: { email: uniqueEmail(), userType: 'SERVICE' } },
    });
    expectError(result, 400, 'enum', 'userType');
  });

  test('users cannot be deleted through the API', async ({ request }) => {
    // spec C12: deactivate instead
    const id = await newUser(request);
    expectError(await call(request, admin, 'DELETE', `/api/users/${id}`), 403, 'FORBIDDEN');
    expect((await readUser(request, id)).status).toBe('ACTIVE');
  });

  test('a member cannot write users', async ({ request }) => {
    // spec R15, C19: no MANAGE_USERS, MODIFY_ALL_DATA or VIEW_ALL_DATA on the Standard User profile
    const memberClient = need(member, WAITS.member);
    const self = await identityOf(request, memberClient);
    expectError(
      await call(request, memberClient, 'POST', '/api/users', { data: { type: 'users', attributes: { email: uniqueEmail() } } }),
      403,
    );
    expectError(
      await call(request, memberClient, 'PATCH', `/api/users/${self.userId}`, patch(self.userId, { firstName: 'x' })),
      403,
    );
    expectError(await call(request, memberClient, 'GET', '/api/users'), 403);
  });

  test('a member creating a user with an existing email gets 403', async ({ request }) => {
    // spec R15 (review finding 17): the permission stage runs before validation, so a refused
    // caller never learns from `400 unique` that an email exists
    const memberClient = need(member, WAITS.member);
    const taken = (await identityOf(request, admin)).email;
    const result = await call(request, memberClient, 'POST', '/api/users', {
      data: { type: 'users', attributes: { email: taken } },
    });
    expectError(result, 403, 'FORBIDDEN');
  });

  test("a tenant admin cannot change a platform admin's email or status", async ({ request }) => {
    // spec C23 (review finding 1): a grant holder's account is managed only by platform admins
    test.skip(!ALLOW_MUTATION, WAITS.mutation);
    const client = need(platform, WAITS.platform);
    const tenantId = await ownTenantId(request, admin);
    const email = uniqueEmail();
    const id = await newUser(request, { email });
    const granted = await grantPlatformAdmin(request, client, tenantId, id);
    expect(granted.status, JSON.stringify(granted.body)).toBe(201);
    try {
      const standard = await profileId(request, admin, 'Standard User');
      for (const attributes of [
        { email: uniqueEmail() },
        { status: 'INACTIVE' },
        { username: `acc-p106-${token()}` },
        { profileId: standard },
      ]) {
        const result = await call(request, admin, 'PATCH', `/api/users/${id}`, patch(id, attributes));
        expectError(result, 403, 'FORBIDDEN');
        expectDetail(result, 'Platform admins are managed by platform admins');
      }
      const user = await readUser(request, id);
      expect(user).toMatchObject({ email, status: 'ACTIVE' });
    } finally {
      expect((await revokePlatformAdmin(request, client, resourceOf(granted).id)).status).toBe(204);
    }
    // Once the grant is revoked, the tenant admin manages the user again.
    const after = await call(request, admin, 'PATCH', `/api/users/${id}`, patch(id, { firstName: 'Revoked' }));
    expect(after.status, JSON.stringify(after.body)).toBe(200);
  });

  test("a deactivated user's token stops working", async ({ playwright, request }) => {
    // spec R17, C16: the edge drops the cached principal on kn.inval.principal.<userId>. A fresh
    // signed-in user, not the shared member: deactivation revokes every grant (R17), and a
    // replacement PAT could not stand in for the member, since a PAT never mints (p2/01 C2).
    test.skip(!slicesBuilt('09a', '10'), runsWhen('09a', '10'));
    const user = await signedInUser(playwright, request);
    expect((await call(request, user.client, 'GET', '/api/me')).status).toBe(200);
    const off = await call(request, admin, 'PATCH', `/api/users/${user.id}`, patch(user.id, { status: 'INACTIVE' }));
    expect(off.status, JSON.stringify(off.body)).toBe(200);
    await eventually('the deactivated user is refused', async () => {
      return (await call(request, user.client, 'GET', '/api/me')).status === 401;
    });
  });
});
