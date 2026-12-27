/**
 * Slice p5/04: password policy, history and lockout (kn-dev spec specs/p5/04-password-policy.md).
 * Black-box, through the edge. Every case changes tenant A's policy settings for its own length
 * and puts them back, so the cases run one at a time (playwright.config.ts: one worker).
 */
import { wire } from '../../support/wire';
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  adminForMutation, as, attemptSignIn, attributesOf, auditEntry, call, changePassword, clearTenantSetting,
  createTenantSetting, createUser, dataOf, errorCodes, errorDetails, formWith, isRecord, issuerCommand, issuerOf, newPassword,
  platformForMutation, putTenantSetting, readSetting, relatedId, retireUser, show, signIn, unknownId,
  userWithPassword, whoAmI, withBrowser, withTenantSettings, type ApiClient, type Form,
} from '../support/auth';
import { registerRunSecret } from '../../support/run-secrets.mjs';
import { forSlice } from '../support/slices';

const DEPTH = 'identity.password.history-depth';
const MAX_AGE = 'identity.password.max-age-days';
const CLASSES = 'identity.password.required-character-classes';
const REFUSAL_LIMIT = 'identity.password.history-refusal-limit';
const THRESHOLD = 'identity.password.lockout-threshold';
const REUSED = 'Password was recently used';
const SIGN_IN_FAILURE = 'Invalid email or password. Please try again.';

/** Signs in as the user and changes the password; returns the answer. */
async function change(
  playwright: Parameters<Parameters<typeof test>[2]>[0]['playwright'],
  request: APIRequestContext,
  email: string,
  current: string,
  next: string,
) {
  const token = await withBrowser(playwright, (browser) => signIn(browser, email, current));
  return changePassword(request, token, current, next);
}

/** A successful change (spec p1/09b, p2/40 A22): `201` `password-changes`. */
function expectChanged(answer: Awaited<ReturnType<typeof changePassword>>, label: string): void {
  expect(answer.status, `${label}: ${show(answer)}`).toBe(201);
  expect(dataOf(answer).type, label).toBe('password-changes');
}

/** `POST I/account-unlocks` (spec C10). */
function unlock(request: APIRequestContext, api: ApiClient, attributes: Record<string, unknown>) {
  return issuerCommand(request, api, 'account-unlocks', attributes);
}

/** Locks `email`'s account with `threshold` wrong passwords on the sign-in form. */
async function lock(
  playwright: Parameters<Parameters<typeof test>[2]>[0]['playwright'],
  email: string,
  password: string,
  threshold: number,
): Promise<void> {
  await withBrowser(playwright, async (browser) => {
    for (let attempt = 0; attempt < threshold; attempt += 1) {
      const failed = await attemptSignIn(browser, email, `${password}-wrong-${attempt}`);
      expect(failed.callback, `attempt ${attempt + 1}`).toBeNull();
      expect(failed.posted.text).toContain(SIGN_IN_FAILURE);
    }
    const locked = await attemptSignIn(browser, email, password);
    expect(locked.callback, 'locked: the right password fails like a wrong one').toBeNull();
    expect(locked.posted.text).toContain(SIGN_IN_FAILURE);
  });
}

test.describe('P5.04 the policy settings', forSlice('p5/04'), () => {
  test('the new policy settings have their defaults and take a tenant value', async ({ request }) => {
    const api = adminForMutation();
    // R2, C3: the defaults of a tenant that set nothing
    for (const [key, value] of [[DEPTH, 3], [REFUSAL_LIMIT, 5], [MAX_AGE, 0], [CLASSES, []]] as const) {
      await clearTenantSetting(request, api, key);
      const read = await readSetting(request, api, key);
      expect(read.status, show(read)).toBe(200);
      expect(attributesOf(read).value, key).toEqual(value);
    }
    // R1, C1: the tenant admin (MANAGE_USERS) stores a tenant value, and it is the effective one
    await withTenantSettings(request, api, { [DEPTH]: 5, [MAX_AGE]: 90, [CLASSES]: ['digit'] }, async () => {
      expect(attributesOf(await readSetting(request, api, DEPTH)).value).toBe(5);
      expect(attributesOf(await readSetting(request, api, MAX_AGE)).value).toBe(90);
      expect(attributesOf(await readSetting(request, api, CLASSES)).value).toEqual(['digit']);
    });
  });

  test('a value out of bounds is refused and the stored value stays', async ({ request }) => {
    const api = adminForMutation();
    await withTenantSettings(request, api, { [DEPTH]: 4 }, async () => {
      // R12, C3: depth 1–24, refusal limit 3–20, age 0–3650, classes from the four names, each once
      for (const [key, value] of [
        [DEPTH, 25], [DEPTH, 0], [REFUSAL_LIMIT, 2], [REFUSAL_LIMIT, 21], [MAX_AGE, 3651], [MAX_AGE, -1],
        [CLASSES, ['emoji']], [CLASSES, ['digit', 'digit']],
      ] as const) {
        const refused = await putTenantSetting(request, api, key, value);
        expect(refused.status, `${key} = ${JSON.stringify(value)}: ${show(refused)}`).toBe(400);
      }
      expect(attributesOf(await readSetting(request, api, DEPTH)).value, 'nothing of a refused write is stored').toBe(4);
    });
  });

  test('a member without MANAGE_USERS cannot change the policy', async ({ playwright, request }) => {
    const api = adminForMutation();
    const member = await userWithPassword(playwright, request, api);
    try {
      const token = await withBrowser(playwright, (browser) => signIn(browser, member.email, member.password));
      // R1: a Standard User holds no MANAGE_USERS; the write goes straight to the API, no lookup first
      const refused = await createTenantSetting(request, as(api, token, 'member'), DEPTH, 10);
      expect(refused.status, show(refused)).toBe(403);
      expect(errorCodes(refused)).toContain('FORBIDDEN');
    } finally {
      await retireUser(request, api, member.id);
    }
  });
});

test.describe('P5.04 password history', forSlice('p5/04'), () => {
  test('a password change refuses a password from the history', async ({ playwright, request }) => {
    const api = adminForMutation();
    await withTenantSettings(request, api, { [DEPTH]: 3 }, async () => {
      const user = await userWithPassword(playwright, request, api);
      try {
        const first = user.password;
        const second = newPassword();
        const third = newPassword();
        expectChanged(await change(playwright, request, user.email, first, second), 'first to second');
        expectChanged(await change(playwright, request, user.email, second, third), 'second to third');
        // R5, C6: the first password is one of the last three (third, second, first)
        const reused = await change(playwright, request, user.email, third, first);
        expect(reused.status, show(reused)).toBe(400);
        expect(errorDetails(reused)).toContain(REUSED);
        // a password never used is accepted
        expectChanged(await change(playwright, request, user.email, third, newPassword()), 'a fresh password');
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });

  test('the history depth counts the current password', async ({ playwright, request }) => {
    const api = adminForMutation();
    await withTenantSettings(request, api, { [DEPTH]: 2 }, async () => {
      const user = await userWithPassword(playwright, request, api);
      try {
        const first = user.password;
        const second = newPassword();
        const third = newPassword();
        expectChanged(await change(playwright, request, user.email, first, second), 'first to second');
        expectChanged(await change(playwright, request, user.email, second, third), 'second to third');
        // C3: depth 2 is the current (third) and the one before (second)
        const reused = await change(playwright, request, user.email, third, second);
        expect(reused.status, show(reused)).toBe(400);
        expect(errorDetails(reused)).toContain(REUSED);
        // R7: the first is beyond the depth and may come back
        expectChanged(await change(playwright, request, user.email, third, first), 'back to the first');
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });

  test('the forced change refuses a password from the history', async ({ playwright, request }) => {
    const api = adminForMutation();
    await withTenantSettings(request, api, { [DEPTH]: 3 }, async () => {
      const user = await userWithPassword(playwright, request, api);
      try {
        const first = user.password;
        const second = newPassword();
        expectChanged(await change(playwright, request, user.email, first, second), 'first to second');
        // spec p2/17 R5: the admin reset flags the credential; the old password reaches only the change form
        const reset = await issuerCommand(request, api, 'admin-password-resets', { userId: user.id });
        expect(reset.status, show(reset)).toBe(202);
        await withBrowser(playwright, async (browser) => {
          const attempt = await attemptSignIn(browser, user.email, second);
          expect(attempt.callback, 'a flagged credential gets no code').toBeNull();
          const form = formWith(attempt.posted, 'newPassword');
          expect(form, `the change form; got ${attempt.posted.status}: ${attempt.posted.text.slice(0, 200)}`).not.toBeNull();
          // R5, C6: the forced change checks the history too
          const refused = await browser.postForm((form as Form).action, {
            ...(form as Form).hidden, currentPassword: second, newPassword: first, confirmPassword: first,
          });
          expect(refused.text).toContain(REUSED);
          expect(refused.location, 'no sign-in on a refused change').toBeNull();
        });
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });
});

test.describe('P5.04 character classes', forSlice('p5/04'), () => {
  test('a password without a required class is refused, one message per class', async ({ playwright, request }) => {
    const api = adminForMutation();
    await withTenantSettings(request, api, { [CLASSES]: ['uppercase', 'digit', 'symbol'] }, async () => {
      const user = await userWithPassword(playwright, request, api);
      try {
        // R4, C9: twenty lowercase letters miss three classes, each its own error object
        const weak = `${'abcdefghij'.repeat(2)}`;
        registerRunSecret(weak);
        const refused = await change(playwright, request, user.email, user.password, weak);
        expect(refused.status, show(refused)).toBe(400);
        const details = errorDetails(refused);
        expect(details).toContain('Password must contain at least one uppercase letter');
        expect(details).toContain('Password must contain at least one digit');
        expect(details).toContain('Password must contain at least one special character');
        expect(details).not.toContain('Password must contain at least one lowercase letter');
        // a password with every required class is accepted
        expectChanged(await change(playwright, request, user.email, user.password, newPassword()), 'a compliant password');
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });
});

test.describe('P5.04 password age', forSlice('p5/04'), () => {
  test('a password younger than the maximum age signs in', async ({ playwright, request }) => {
    const api = adminForMutation();
    // R8, C7: a maximum age stops only a password older than it (an old password needs a moved
    // clock: kn-identity's password::expiry integration tests)
    await withTenantSettings(request, api, { [MAX_AGE]: 30 }, async () => {
      const user = await userWithPassword(playwright, request, api);
      try {
        await withBrowser(playwright, async (browser) => {
          const attempt = await attemptSignIn(browser, user.email, user.password);
          expect(attempt.callback, `a fresh password signs in; got ${attempt.posted.status}: ${attempt.posted.text.slice(0, 200)}`).not.toBeNull();
        });
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });
});

test.describe('P5.04 the admin unlock', forSlice('p5/04'), () => {
  test('an admin unlock lets a locked user sign in again', async ({ playwright, request }) => {
    const api = adminForMutation();
    await withTenantSettings(request, api, { [THRESHOLD]: 3 }, async () => {
      const user = await userWithPassword(playwright, request, api);
      try {
        // R9: three failures lock the account
        await lock(playwright, user.email, user.password, 3);
        // R10, C10: the unlock answers the command resource
        const unlocked = await unlock(request, api, { userId: user.id });
        expect(unlocked.status, show(unlocked)).toBe(201);
        expect(dataOf(unlocked).type).toBe('account-unlocks');
        expect(typeof dataOf(unlocked).id).toBe('string');
        expect(attributesOf(unlocked).userId).toBe(user.id);
        expect(attributesOf(unlocked).wasLocked).toBe(true);
        expect(Number.isNaN(Date.parse(String(attributesOf(unlocked).unlockedAt)))).toBe(false);
        expect(unlocked.headers['cache-control'] ?? '').toContain('no-store');
        expect(unlocked.headers.location).toBeUndefined();
        // the right password signs in again
        await withBrowser(playwright, async (browser) => {
          const attempt = await attemptSignIn(browser, user.email, user.password);
          expect(attempt.callback, `signs in after the unlock; got ${attempt.posted.text.slice(0, 200)}`).not.toBeNull();
        });
        // C14: the unlock is audited, with the admin as actor
        const entry = await auditEntry(request, api, 'account.unlocked', user.id);
        const attributes = isRecord(entry.attributes) ? entry.attributes : {};
        expect(attributes.actorType).toBe('user');
        expect(relatedId(entry, 'actor')).toBe((await whoAmI(request, api)).userId);
        expect(relatedId(entry, 'user')).toBe(user.id);
        expect(isRecord(attributes.details) ? attributes.details.wasLocked : undefined).toBe(true);
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });

  test('unlocking a user who is not locked answers wasLocked false', async ({ playwright, request }) => {
    const api = adminForMutation();
    const user = await userWithPassword(playwright, request, api);
    try {
      const unlocked = await unlock(request, api, { userId: user.id });
      expect(unlocked.status, show(unlocked)).toBe(201);
      expect(attributesOf(unlocked).wasLocked).toBe(false);
    } finally {
      await retireUser(request, api, user.id);
    }
  });

  test("an unlock of an unknown user or another tenant's user answers 404", async ({ request }) => {
    const api = adminForMutation();
    const unknown = await unlock(request, api, { userId: wire('usr', unknownId()) });
    expect(unknown.status, show(unknown)).toBe(404);
    expect(errorCodes(unknown)).toContain('NOT_FOUND');
    // R10: a user of another tenant (the platform admin, in its own tenant) is not found in the caller's
    const operator = await whoAmI(request, platformForMutation());
    test.skip(operator.tenantId === (await whoAmI(request, api)).tenantId, 'needs the platform admin outside tenant A');
    const foreign = await unlock(request, api, { userId: operator.userId });
    expect(foreign.status, show(foreign)).toBe(404);
  });

  test('a platform admin unlocks a user of another tenant with tenantId', async ({ playwright, request }) => {
    const api = adminForMutation();
    const operatorApi = platformForMutation();
    const tenantA = (await whoAmI(request, api)).tenantId;
    test.skip((await whoAmI(request, operatorApi)).tenantId === tenantA, 'needs the platform admin outside tenant A');
    await withTenantSettings(request, api, { [THRESHOLD]: 3 }, async () => {
      const user = await userWithPassword(playwright, request, api);
      try {
        await lock(playwright, user.email, user.password, 3);
        // C10: spec p2/17 R1's cross-tenant rule: an effective platform admin names the tenant
        const unlocked = await unlock(request, operatorApi, { userId: user.id, tenantId: tenantA });
        expect(unlocked.status, show(unlocked)).toBe(201);
        expect(attributesOf(unlocked).wasLocked).toBe(true);
        const entry = await auditEntry(request, api, 'account.unlocked', user.id);
        expect(isRecord(entry.attributes) ? entry.attributes.actorType : undefined).toBe('platform-admin');
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });

  test('an unlock with the wrong type answers 409 and an extra attribute 400', async ({ request }) => {
    const api = adminForMutation();
    const wrongType = await call(request, api, 'POST', `${issuerOf(api)}/account-unlocks`, {
      data: { type: 'admin-password-resets', attributes: { userId: wire('usr', unknownId()) } },
    });
    expect(wrongType.status, show(wrongType)).toBe(409);
    expect(errorCodes(wrongType)).toContain('TYPE_CONFLICT');
    // C10: no attribute but userId and tenantId is accepted
    const extra = await unlock(request, api, { userId: wire('usr', unknownId()), resetPassword: true });
    expect(extra.status, show(extra)).toBe(400);
    expect(errorCodes(extra)).toContain('INVALID_PAYLOAD');
    const malformed = await unlock(request, api, { userId: 'not-a-uuid' });
    expect(malformed.status, show(malformed)).toBe(400);
  });

  test('an unlock without a caller is 401, and without MANAGE_USERS 403', async ({ playwright, request }) => {
    const api = adminForMutation();
    const anonymous = await unlock(request, as(api, null, 'nobody'), { userId: wire('usr', unknownId()) });
    expect(anonymous.status, show(anonymous)).toBe(401);
    const member = await userWithPassword(playwright, request, api);
    try {
      const token = await withBrowser(playwright, (browser) => signIn(browser, member.email, member.password));
      // C10: refused before the target is looked up, so an unknown id is 403 too
      const refused = await unlock(request, as(api, token, 'member'), { userId: wire('usr', unknownId()) });
      expect(refused.status, show(refused)).toBe(403);
      const self = await unlock(request, as(api, token, 'member'), { userId: member.id });
      expect(self.status, show(self)).toBe(403);
    } finally {
      await retireUser(request, api, member.id);
    }
  });

  test('a PAT cannot unlock', async ({ request }) => {
    const api = adminForMutation();
    const minted = await call(request, api, 'POST', '/api/me/tokens', {
      data: { type: 'personal-access-tokens', attributes: {
        name: `p5-04-unlock-${unknownId()}`, expiresAt: new Date(Date.now() + 3600_000).toISOString(),
      } },
    });
    expect(minted.status, show(minted)).toBe(201);
    const id = String(dataOf(minted).id);
    try {
      const secret = String(attributesOf(minted).token);
      registerRunSecret(secret);
      // C11: the credential-issuance tag refuses a PAT before the target is looked up
      const refused = await unlock(request, as(api, secret, 'admin PAT'), { userId: wire('usr', unknownId()) });
      expect(refused.status, show(refused)).toBe(403);
    } finally {
      expect((await call(request, api, 'DELETE', `/api/me/tokens/${id}`)).status).toBe(204);
    }
  });

  test('an unlock of a user with no credential answers 409', async ({ request }) => {
    const api = adminForMutation();
    const user = await createUser(request, api);
    try {
      const refused = await unlock(request, api, { userId: user.id });
      expect(refused.status, show(refused)).toBe(409);
      expect(errorCodes(refused)).toContain('CREDENTIAL_MISSING');
    } finally {
      await retireUser(request, api, user.id);
    }
  });
});

test.describe('P5.04 the setup pages', forSlice('p5/04'), () => {
  test('the policy page and the unlock action are seeded', async ({ request }) => {
    const api = adminForMutation();
    // C13: the view is kn.settings over the category password-policy
    const views = await call(request, api, 'GET', '/api/ui-views?filter[name][eq]=core.password-policy');
    expect(views.status, show(views)).toBe(200);
    const view = (Array.isArray(views.body.data) ? views.body.data.filter(isRecord) : [])[0] ?? {};
    const attributes = isRecord(view.attributes) ? view.attributes : {};
    const definition = isRecord(attributes.definition) ? attributes.definition : {};
    const nodes = Array.isArray(definition.nodes) ? definition.nodes.filter(isRecord) : [];
    expect(nodes.map((node) => node.type)).toContain('kn.settings');
    const settings = nodes.find((node) => node.type === 'kn.settings') ?? {};
    expect(isRecord(settings.props) ? settings.props.category : undefined).toBe('password-policy');
    // C13: its setup route
    const routes = await call(request, api, 'GET', '/api/ui-routes?filter[name][eq]=core.password-policy');
    expect(routes.status, show(routes)).toBe(200);
    const route = (Array.isArray(routes.body.data) ? routes.body.data.filter(isRecord) : [])[0] ?? {};
    const routeAttributes = isRecord(route.attributes) ? route.attributes : {};
    expect(routeAttributes.path).toBe('/password-policy');
    expect(routeAttributes.area).toBe('setup');
    // C2: every policy key is in the category the page reads
    const listed = await call(request, api, 'GET', '/api/admin/settings?filter[category][eq]=password-policy');
    expect(listed.status, show(listed)).toBe(200);
    const keys = (Array.isArray(listed.body.data) ? listed.body.data.filter(isRecord) : [])
      .map((row) => (isRecord(row.attributes) ? row.attributes.key : undefined));
    for (const key of [DEPTH, MAX_AGE, CLASSES, THRESHOLD, 'identity.password.lockout-duration-seconds',
      'identity.password.min-length', 'identity.password.max-length', 'identity.password.dictionary-check',
      'identity.password.personal-data-check']) {
      expect(keys, key).toContain(key);
    }
    expect(keys, 'platform-only hashing keys stay in identity').not.toContain('identity.password.argon2');
    // C12: the users' detail page offers Unlock
    const detail = await call(request, api, 'GET', '/api/ui-views?filter[name][eq]=core.users.detail');
    expect(detail.status, show(detail)).toBe(200);
    expect(JSON.stringify(detail.body)).toContain('core.users.unlock');
  });
});
