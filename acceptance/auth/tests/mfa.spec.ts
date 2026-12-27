/**
 * Slice p5/05: MFA, TOTP and recovery codes, admin status and reset (kn-dev spec
 * specs/p5/05-mfa.md). Black-box, through the edge. The cases change the seeded password method's
 * rule to `profiles` with a scratch profile only (support/mfa.ts → withMfaProfile), so tenant A's
 * admin is never asked for a factor, and put it back. `always` changes every user of the tenant, so
 * it is an internal test (spec C4). A reset needs a recent sign-in (spec C11 → Step-up): those
 * cases use a System Administrator who has just signed in (freshAdmin). One worker.
 */
import { storedId } from '../../support/wire';
import { expect, test } from '@playwright/test';
import { expectNoCode } from '../../support/no-code';
import {
  adminForMutation, as, attemptSignIn, attributesOf, auditEntry, call, createUser, dataOf, errorCodes, eventually,
  formWith, isRecord, issuerOf, platformForMutation, readSetting, relatedId, retireUser, show, unknownId, userWithPassword, whoAmI,
  withBrowser, type ApiClient,
} from '../support/auth';
import {
  TYPE, answerCode, answerRecovery, cancelForm, continueSignIn, currentStep, directLogin, elementHref, enrol,
  enrolUser, factorsOf, freshAdmin, isChallenge, isEnrolment, nextStep, oneFactor, passwordRule, redeem, seedOf,
  submit, totp, userOf, withMfaProfile, wrongCode,
} from '../support/mfa';
import { changeRow, createRow, dropRow, expectRefused, passwordMethod, patchRow } from '../support/sign-in';
import { registerRunSecret } from '../../support/run-secrets.mjs';
import { forSlice } from '../support/slices';
import { decodeEntities } from '../support/entities';

const INVALID_CODE = 'Invalid verification code. Please try again.';
const LOCKED = 'Too many failed attempts. Please try again later.';

/** Mints a PAT for the caller of `api`; returns its secret and a function that revokes it. */
async function mintPat(request: Parameters<typeof call>[0], api: ApiClient): Promise<{ secret: string; revoke: () => Promise<void> }> {
  const minted = await call(request, api, 'POST', '/api/me/tokens', {
    data: { type: 'personal-access-tokens', attributes: {
      name: `p5-05-${unknownId()}`, expiresAt: new Date(Date.now() + 3600_000).toISOString(),
    } },
  });
  expect(minted.status, show(minted)).toBe(201);
  const id = String(dataOf(minted).id);
  const secret = String(attributesOf(minted).token);
  registerRunSecret(secret);
  return {
    secret,
    revoke: async () => {
      expect((await call(request, api, 'DELETE', `/api/me/tokens/${id}`)).status).toBe(204);
    },
  };
}
/** An audit entry's `details`, or `{}`. */
function details(entry: Record<string, unknown>): Record<string, unknown> {
  const attributes = isRecord(entry.attributes) ? entry.attributes : {};
  return isRecord(attributes.details) ? attributes.details : {};
}

/** A factor resource's attributes, or `{}`. */
function factorAttributes(factor: Record<string, unknown> | null): Record<string, unknown> {
  return factor !== null && isRecord(factor.attributes) ? factor.attributes : {};
}

const MFA_REQUIRED = {
  error: 'mfa_required',
  error_description: 'This account requires multi-factor authentication; use the browser sign-in',
};

test.describe('P5.05 the rule', forSlice('p5/05'), () => {
  test('profiles asks only the named profiles', async ({ playwright, request }) => {
    const api = adminForMutation();
    await withMfaProfile(request, async (profile) => {
      const named = await userOf(playwright, request, api, profile);
      const other = await userWithPassword(playwright, request, api);
      try {
        await withBrowser(playwright, async (browser) => {
          const attempt = await attemptSignIn(browser, named.email, named.password);
          expect(isEnrolment(attempt.posted), attempt.posted.text.slice(0, 300)).toBe(true);
        });
        await withBrowser(playwright, async (browser) => {
          // C4 step 3: a Standard User has no factor and is not named, so the password is enough
          const attempt = await attemptSignIn(browser, other.email, other.password);
          expect(attempt.callback, attempt.posted.text.slice(0, 300)).not.toBeNull();
        });
      } finally {
        await retireUser(request, api, named.id);
        await retireUser(request, api, other.id);
      }
    });
  });

  test('an enrolled user is challenged even when the rule is never', async ({ playwright, request }) => {
    const api = adminForMutation();
    let enrolled: Awaited<ReturnType<typeof enrolUser>> | null = null;
    await withMfaProfile(request, async (profile) => {
      enrolled = await enrolUser(playwright, await userOf(playwright, request, api, profile));
    });
    expect(await passwordRule(request)).toEqual({ required: 'never' });
    const user = enrolled as unknown as Awaited<ReturnType<typeof enrolUser>>;
    try {
      await new Promise((resolve) => setTimeout(resolve, Number(process.env.SETTLE_MS ?? '2000')));
      await withBrowser(playwright, async (browser) => {
        const attempt = await attemptSignIn(browser, user.email, user.password);
        // C4 step 1
        expectNoCode(attempt.callback);
        expect(isChallenge(attempt.posted), attempt.posted.text.slice(0, 300)).toBe(true);
      });
    } finally {
      await retireUser(request, api, user.id);
    }
  });

  test('an unknown profile in the rule is refused', async ({ request }) => {
    adminForMutation();
    const row = await passwordMethod(request);
    const reply = await patchRow(request, TYPE, String(row.id), {
      mfa: { required: 'profiles', profiles: [`no-such-profile-${unknownId()}`] },
    });
    // C2 step 4a
    expectRefused(reply, 400, 'AUTH_METHOD_PROFILE_UNKNOWN', '/data/attributes/mfa/profiles/0');
    expect(await passwordRule(request)).toEqual({ required: 'never' });
  });

  test('a profile a rule names cannot be deleted', async ({ request }) => {
    adminForMutation();
    const profile = `acc-mfa-del-${Date.now().toString(36)}`;
    const id = await createRow(request, 'profiles', { name: profile, description: 'p5/05 acceptance' });
    const restore = await changeRow(request, TYPE, await passwordMethod(request), { mfa: { required: 'profiles', profiles: [profile] } });
    try {
      const api = adminForMutation();
      const refused = await call(request, api, 'DELETE', `/api/profiles/${id}`);
      // C2 → Profiles in use: meta.dependants names the auth-methods row
      expect(refused.status, show(refused)).toBe(409);
      expect(errorCodes(refused)).toContain('IN_USE');
      expect(JSON.stringify(refused.body)).toContain('auth-methods');
    } finally {
      await restore();
      await dropRow(request, 'profiles', id);
    }
  });

  test('acceptAmr is refused on a password method', async ({ request }) => {
    adminForMutation();
    const row = await passwordMethod(request);
    const reply = await patchRow(request, TYPE, String(row.id), { mfa: { required: 'never', acceptAmr: ['mfa'] } });
    // C2 step 4b, C3: acceptAmr is for oidc methods only
    expectRefused(reply, 400, 'AUTH_METHOD_NOT_SERVED', '/data/attributes/mfa/acceptAmr');
  });
});

test.describe('P5.05 enrolment', forSlice('p5/05'), () => {
  test('enrolment shows the seed, the otpauth URI and an inline QR code', async ({ playwright, request }) => {
    const api = adminForMutation();
    await withMfaProfile(request, async (profile) => {
      const user = await userOf(playwright, request, api, profile);
      try {
        await withBrowser(playwright, async (browser) => {
          const { posted } = await attemptSignIn(browser, user.email, user.password);
          const seed = seedOf(posted);
          // C5: 160 bits are 32 base32 characters
          expect(seed).toMatch(/^[A-Z2-7]{32}$/);
          const uri = elementHref(posted, 'mfa-uri');
          expect(uri, 'the otpauth URI').not.toBeNull();
          registerRunSecret(uri as string);
          const parsed = new URL(uri as string);
          expect(parsed.protocol).toBe('otpauth:');
          expect(parsed.host).toBe('totp');
          expect(parsed.searchParams.get('secret')).toBe(seed);
          expect(parsed.searchParams.get('algorithm')).toBe('SHA1');
          expect(parsed.searchParams.get('digits')).toBe('6');
          expect(parsed.searchParams.get('period')).toBe('30');
          // C16: the issuer is the tenant's display name, and the label's prefix
          const issuer = parsed.searchParams.get('issuer');
          expect(issuer, 'the otpauth issuer').not.toBeNull();
          expect(decodeURIComponent(parsed.pathname)).toBe(`/${issuer as string}:${user.email}`);
          // C6: every MFA page is no-store
          expect(posted.headers['cache-control'] ?? '').toContain('no-store');
          // C8: the QR code is inline; nothing the page loads is on another origin
          expect(posted.text).toMatch(/<svg\b/i);
          for (const src of posted.text.matchAll(/\b(?:src|href)\s*=\s*"([^"]*)"/gi)) {
            const target = decodeEntities(src[1]);
            if (/^(otpauth|data|#)/i.test(target)) continue;
            expect(new URL(target, posted.url).origin, `a reference to ${target}`).toBe(new URL(posted.url).origin);
          }
        });
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });

  test('a wrong enrolment code keeps the seed', async ({ playwright, request }) => {
    const api = adminForMutation();
    await withMfaProfile(request, async (profile) => {
      const user = await userOf(playwright, request, api, profile);
      try {
        await withBrowser(playwright, async (browser) => {
          const { posted } = await attemptSignIn(browser, user.email, user.password);
          const seed = seedOf(posted);
          const again = await submit(browser, posted, 'code', { code: wrongCode(seed) });
          // R4: the same seed, an error, no factor yet
          expect(again.text).toContain(INVALID_CODE);
          expect(seedOf(again)).toBe(seed);
        });
        expect(oneFactor(await factorsOf(request, api, issuerOf(api), user.id))).toBeNull();
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });

  test('enrolment shows the recovery codes once and continue finishes the sign-in', async ({ playwright, request }) => {
    const api = adminForMutation();
    await withMfaProfile(request, async (profile) => {
      const user = await userOf(playwright, request, api, profile);
      try {
        await withBrowser(playwright, async (browser) => {
          const attempt = await attemptSignIn(browser, user.email, user.password);
          const { codes, codesPage } = await enrol(browser, attempt.posted);
          expect(codesPage.headers['cache-control'] ?? '').toContain('no-store');
          // C17, C10: identity.mfa.recovery-codes (default 10) codes of 10 characters
          expect(codes.length).toBe(10);
          for (const code of codes) {
            expect(code).toMatch(/^[0-9a-hjkmnp-tv-z]{5}-[0-9a-hjkmnp-tv-z]{5}$/);
          }
          expect(new Set(codes).size).toBe(codes.length);
          const callback = await continueSignIn(browser, codesPage);
          expect(callback, 'continue finishes the sign-in').not.toBeNull();
          await redeem(browser, attempt, callback as URL);
        });
        const factor = oneFactor(await factorsOf(request, api, issuerOf(api), user.id));
        expect(factor).not.toBeNull();
        expect(factorAttributes(factor).recoveryCodesLeft).toBe(10);
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });
});

test.describe('P5.05 the challenge', forSlice('p5/05'), () => {
  test('a valid code finishes the sign-in', async ({ playwright, request }) => {
    const api = adminForMutation();
    await withMfaProfile(request, async (profile) => {
      const user = await enrolUser(playwright, await userOf(playwright, request, api, profile));
      try {
        await withBrowser(playwright, async (browser) => {
          const attempt = await attemptSignIn(browser, user.email, user.password);
          expect(isChallenge(attempt.posted), attempt.posted.text.slice(0, 300)).toBe(true);
          // C7: a step after the enrolment's, within the skew
          const { callback } = await answerCode(browser, attempt.posted, totp(user.seed, user.step + 1));
          expect(callback, 'a code').not.toBeNull();
          await redeem(browser, attempt, callback as URL);
        });
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });

  test('a code is accepted once', async ({ playwright, request }) => {
    const api = adminForMutation();
    await withMfaProfile(request, async (profile) => {
      const user = await enrolUser(playwright, await userOf(playwright, request, api, profile));
      try {
        await withBrowser(playwright, async (browser) => {
          const attempt = await attemptSignIn(browser, user.email, user.password);
          // R5, C7: the enrolment spent its step; a replay reads as a wrong code
          const { page, callback } = await answerCode(browser, attempt.posted, totp(user.seed, user.step));
          expectNoCode(callback);
          expect(page.text).toContain(INVALID_CODE);
          // an older step after a newer one is replayed too
          const used = currentStep() + 1;
          const ok = await answerCode(browser, page, totp(user.seed, used));
          expect(ok.callback, ok.page.text.slice(0, 300)).not.toBeNull();
        });
        await withBrowser(playwright, async (browser) => {
          const attempt = await attemptSignIn(browser, user.email, user.password);
          const { page, callback } = await answerCode(browser, attempt.posted, totp(user.seed, currentStep()));
          expectNoCode(callback);
          expect(page.text).toContain(INVALID_CODE);
        });
        // C15: only the audit reason tells a replay apart
        const entry = await auditEntry(request, api, 'sign-in.failed', user.id);
        expect(details(entry).reason).toBe('mfa-replayed');
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });

  test('a recovery code signs in once', async ({ playwright, request }) => {
    const api = adminForMutation();
    await withMfaProfile(request, async (profile) => {
      const user = await enrolUser(playwright, await userOf(playwright, request, api, profile));
      try {
        const code = user.codes[0];
        await withBrowser(playwright, async (browser) => {
          const attempt = await attemptSignIn(browser, user.email, user.password);
          // R7: trimmed and case-insensitive; the dash is optional
          const { callback } = await answerRecovery(browser, attempt.posted, `  ${code.replace('-', '').toUpperCase()} `);
          expect(callback, 'the recovery code signs in').not.toBeNull();
        });
        await withBrowser(playwright, async (browser) => {
          const attempt = await attemptSignIn(browser, user.email, user.password);
          const { page, callback } = await answerRecovery(browser, attempt.posted, code);
          expect(callback, 'a spent code').toBeNull();
          expect(page.text).toContain('Invalid recovery code.');
        });
        const factor = oneFactor(await factorsOf(request, api, issuerOf(api), user.id));
        expect(factorAttributes(factor).recoveryCodesLeft).toBe(user.codes.length - 1);
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });

  test('failures lock the second factor', async ({ playwright, request }) => {
    const api = adminForMutation();
    await withMfaProfile(request, async (profile) => {
      const user = await enrolUser(playwright, await userOf(playwright, request, api, profile));
      try {
        await withBrowser(playwright, async (browser) => {
          const attempt = await attemptSignIn(browser, user.email, user.password);
          let page = attempt.posted;
          // identity.mfa.max-failures, default 5 (C10: platform scope only)
          for (let n = 0; n < 5; n += 1) {
            page = (await answerCode(browser, page, wrongCode(user.seed))).page;
          }
          expect(page.text).toContain(LOCKED);
          // R8, C7 step 1: locked, and a right code is refused without a check
          await nextStep();
          const locked = await answerCode(browser, page, totp(user.seed));
          expectNoCode(locked.callback);
          expect(locked.page.text).toContain(LOCKED);
          const recovery = await answerRecovery(browser, locked.page, user.codes[0]);
          expectNoCode(recovery.callback);
        });
        const factor = oneFactor(await factorsOf(request, api, issuerOf(api), user.id));
        expect(factorAttributes(factor).lockedUntil).toEqual(expect.any(String));
        const entry = await auditEntry(request, api, 'mfa.locked', user.id);
        expect(details(entry).failedAttempts).toBe(5);
        expect(details(entry).lockCount).toBe(1);
        const refused = await auditEntry(request, api, 'sign-in.failed', user.id);
        expect(details(refused).reason).toBe('mfa-locked');
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });

  test('a ticket from another browser is refused', async ({ playwright, request }) => {
    const api = adminForMutation();
    await withMfaProfile(request, async (profile) => {
      const user = await enrolUser(playwright, await userOf(playwright, request, api, profile));
      try {
        const challenge = await withBrowser(playwright, async (browser) => (await attemptSignIn(browser, user.email, user.password)).posted);
        await withBrowser(playwright, async (other) => {
          // a failed sign-in gives the other browser its own anonymous cookie
          await attemptSignIn(other, `nobody-${unknownId()}@example.invalid`, 'not-the-password');
          // C6: the ticket is bound to the browser that signed in
          const page = await submit(other, challenge, 'code', { code: totp(user.seed, user.step + 1) });
          expect(page.status).toBe(400);
          expect(page.location).toBeNull();
        });
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });

  test('cancel takes the ticket and goes back to the sign-in form', async ({ playwright, request }) => {
    const api = adminForMutation();
    await withMfaProfile(request, async (profile) => {
      const user = await enrolUser(playwright, await userOf(playwright, request, api, profile));
      try {
        await withBrowser(playwright, async (browser) => {
          const { posted } = await attemptSignIn(browser, user.email, user.password);
          // R9, C6 → Cancel: a form POST I/mfa/cancel, 303 to the client's authorize URL
          const cancel = cancelForm(posted);
          expect(cancel, 'a Cancel form').not.toBeNull();
          let page = await browser.postForm(cancel!.action, cancel!.hidden);
          expect(page.status).toBe(303);
          for (let hop = 0; hop < 8 && page.location !== null; hop += 1) {
            page = await browser.get(page.location);
          }
          expect(formWith(page, 'password'), page.text.slice(0, 300)).not.toBeNull();
          // the ticket is taken: the challenge no longer answers
          const late = await submit(browser, posted, 'code', { code: totp(user.seed, user.step + 1) });
          // C6 → Every MFA route: a taken ticket is the Sign-in error page
          expect(late.status).toBe(400);
          expect(late.location).toBeNull();
        });
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });
});

test.describe('P5.05 direct login', forSlice('p5/05'), () => {
  test('direct login of an enrolled user answers mfa_required', async ({ playwright, request }) => {
    const api = adminForMutation();
    await withMfaProfile(request, async (profile) => {
      const user = await enrolUser(playwright, await userOf(playwright, request, api, profile));
      try {
        const answer = await directLogin(request, user.email, user.password);
        test.skip(answer.status === 404, 'direct login is off on this stack');
        // R11, C9
        expect(answer.status).toBe(401);
        expect(answer.json).toEqual(MFA_REQUIRED);
        const entry = await auditEntry(request, api, 'sign-in.failed', user.id);
        expect(details(entry).reason).toBe('mfa-required');
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });

  test('direct login of a user who must enrol answers mfa_required', async ({ playwright, request }) => {
    const api = adminForMutation();
    await withMfaProfile(request, async (profile) => {
      const user = await userOf(playwright, request, api, profile);
      try {
        const answer = await directLogin(request, user.email, user.password);
        test.skip(answer.status === 404, 'direct login is off on this stack');
        expect(answer.status).toBe(401);
        expect(answer.json).toEqual(MFA_REQUIRED);
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });
});

test.describe('P5.05 status and reset', forSlice('p5/05'), () => {
  test("an admin reads a user's status", async ({ playwright, request }) => {
    const api = adminForMutation();
    await withMfaProfile(request, async (profile) => {
      const user = await enrolUser(playwright, await userOf(playwright, request, api, profile));
      try {
        const factor = oneFactor(await factorsOf(request, api, issuerOf(api), user.id));
        expect(factor).not.toBeNull();
        const attributes = factorAttributes(factor);
        // C11: the status, never the seed
        expect(Object.keys(attributes).sort()).toEqual(['enrolledAt', 'kind', 'lastUsedAt', 'lockedUntil', 'recoveryCodesLeft']);
        expect(attributes.kind).toBe('totp');
        expect(attributes.lockedUntil).toBeNull();
        expect(JSON.stringify(factor)).not.toContain(user.seed);
        expect(relatedId(factor as Record<string, unknown>, 'user')).toBe(storedId('usr', user.id));
        // a user without a factor has an empty list; filter[user] is required
        const none = await createUser(request, api);
        expect(oneFactor(await factorsOf(request, api, issuerOf(api), none.id))).toBeNull();
        await retireUser(request, api, none.id);
        const unfiltered = await call(request, api, 'GET', `${issuerOf(api)}/mfa-factors`);
        expect(unfiltered.status, show(unfiltered)).toBe(400);
        const notUuid = await call(request, api, 'GET', `${issuerOf(api)}/mfa-factors?filter[user]=not-a-uuid`);
        expect(notUuid.status, show(notUuid)).toBe(400);
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });

  test('a member reads only their own status', async ({ playwright, request }) => {
    const api = adminForMutation();
    const member = await userWithPassword(playwright, request, api);
    try {
      const token = await withBrowser(playwright, async (browser) => {
        const attempt = await attemptSignIn(browser, member.email, member.password);
        expect(attempt.callback).not.toBeNull();
        return redeem(browser, attempt, attempt.callback as URL);
      });
      const self = as(api, token, 'member');
      const own = await factorsOf(request, self, issuerOf(api), member.id);
      expect(own.status, show(own)).toBe(200);
      const other = await factorsOf(request, self, issuerOf(api), (await whoAmI(request, api)).userId);
      // Another user's status needs core's MFA_RESET admission; a refusal lists nothing (kn-dev spec p9/07 R25).
      expect(oneFactor(other), show(other)).toBeNull();
      // C11: a PAT may read its user's status (the read route has no credential-issuance tag)
      const pat = await mintPat(request, self);
      try {
        const read = await factorsOf(request, as(api, pat.secret, 'member PAT'), issuerOf(api), member.id);
        expect(read.status, show(read)).toBe(200);
      } finally {
        await pat.revoke();
      }
    } finally {
      await retireUser(request, api, member.id);
    }
  });

  test("a reset removes the factor and ends the user's sessions", async ({ playwright, request }) => {
    const api = adminForMutation();
    await withMfaProfile(request, async (profile) => {
      const user = await userOf(playwright, request, api, profile);
      try {
        // the user enrols and keeps a token
        const token = await withBrowser(playwright, async (browser) => {
          const attempt = await attemptSignIn(browser, user.email, user.password);
          const { codesPage } = await enrol(browser, attempt.posted);
          const callback = await continueSignIn(browser, codesPage);
          return redeem(browser, attempt, callback as URL);
        });
        const factor = oneFactor(await factorsOf(request, api, issuerOf(api), user.id));
        const id = String((factor as Record<string, unknown>).id);
        const fresh = await freshAdmin(playwright, request, api);
        try {
          const reset = await call(request, fresh.client, 'DELETE', `${issuerOf(api)}/mfa-factors/${id}`);
          // R15, C11
          expect(reset.status, show(reset)).toBe(204);
        } finally {
          await retireUser(request, api, fresh.userId);
        }
        expect(oneFactor(await factorsOf(request, api, issuerOf(api), user.id))).toBeNull();
        // C12: the user's grants end, so their token stops working (revocation markers propagate)
        await eventually('the reset user\'s token is refused', async () =>
          (await call(request, as(api, token, 'reset user'), 'GET', `${issuerOf(api)}/userinfo`)).status === 401);
        // the rule still names the profile: the next sign-in enrols again
        await withBrowser(playwright, async (browser) => {
          const attempt = await attemptSignIn(browser, user.email, user.password);
          expect(isEnrolment(attempt.posted), attempt.posted.text.slice(0, 300)).toBe(true);
        });
        const entry = await auditEntry(request, api, 'mfa.reset', user.id);
        expect(details(entry).sessionsEnded).toEqual(expect.any(Number));
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });

  test('a reset needs MANAGE_USERS and refuses a PAT', async ({ playwright, request }) => {
    const api = adminForMutation();
    await withMfaProfile(request, async (profile) => {
      const user = await enrolUser(playwright, await userOf(playwright, request, api, profile));
      try {
        const factor = oneFactor(await factorsOf(request, api, issuerOf(api), user.id));
        const url = `${issuerOf(api)}/mfa-factors/${String((factor as Record<string, unknown>).id)}`;
        expect((await call(request, as(api, null, 'nobody'), 'DELETE', url)).status).toBe(401);
        // the user's own session cannot remove the factor (C11)
        const own = await withBrowser(playwright, async (browser) => {
          const attempt = await attemptSignIn(browser, user.email, user.password);
          const { callback } = await answerCode(browser, attempt.posted, totp(user.seed, user.step + 1));
          return redeem(browser, attempt, callback as URL);
        });
        expect((await call(request, as(api, own, 'the user'), 'DELETE', url)).status).toBe(403);
        // a PAT of a freshly signed-in admin is refused: the route is credential-issuance (C11)
        const fresh = await freshAdmin(playwright, request, api);
        try {
          const pat = await mintPat(request, fresh.client);
          try {
            expect((await call(request, as(api, pat.secret, 'admin PAT'), 'DELETE', url)).status).toBe(403);
          } finally {
            await pat.revoke();
          }
        } finally {
          await retireUser(request, api, fresh.userId);
        }
        expect(oneFactor(await factorsOf(request, api, issuerOf(api), user.id))).not.toBeNull();
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });

  test('a reset of an unknown factor answers 404', async ({ playwright, request }) => {
    const api = adminForMutation();
    const fresh = await freshAdmin(playwright, request, api);
    try {
      const answer = await call(request, fresh.client, 'DELETE', `${issuerOf(api)}/mfa-factors/${unknownId()}`);
      expect(answer.status, show(answer)).toBe(404);
    } finally {
      await retireUser(request, api, fresh.userId);
    }
  });
});

test.describe('P5.05 audit, settings and pages', forSlice('p5/05'), () => {
  test('the audit log has the enrolment, the step and the reset', async ({ playwright, request }) => {
    const api = adminForMutation();
    await withMfaProfile(request, async (profile) => {
      const user = await enrolUser(playwright, await userOf(playwright, request, api, profile));
      try {
        const enrolled = await auditEntry(request, api, 'mfa.enrolled', user.id);
        expect(details(enrolled).kind).toBe('totp');
        expect(details(enrolled).recoveryCodes).toBe(10);
        // C15: sign-in.succeeded is written at completion, with the second factor
        const succeeded = await auditEntry(request, api, 'sign-in.succeeded', user.id);
        expect(details(succeeded).secondFactor).toBe('enrolled');
        await withBrowser(playwright, async (browser) => {
          const attempt = await attemptSignIn(browser, user.email, user.password);
          await answerCode(browser, attempt.posted, wrongCode(user.seed));
        });
        const failed = await auditEntry(request, api, 'sign-in.failed', user.id);
        expect(details(failed).reason).toBe('mfa-wrong-code');
        const factor = oneFactor(await factorsOf(request, api, issuerOf(api), user.id));
        const fresh = await freshAdmin(playwright, request, api);
        try {
          const reset = await call(request, fresh.client, 'DELETE', `${issuerOf(api)}/mfa-factors/${String((factor as Record<string, unknown>).id)}`);
          expect(reset.status, show(reset)).toBe(204);
        } finally {
          await retireUser(request, api, fresh.userId);
        }
        const entry = await auditEntry(request, api, 'mfa.reset', user.id);
        expect(isRecord(entry.attributes) ? entry.attributes.actorType : undefined).toBe('user');
        expect(relatedId(entry, 'actor')).toBe(fresh.userId);
        // never a secret in an entry
        for (const one of [enrolled, succeeded, failed, entry]) {
          expect(JSON.stringify(one)).not.toContain(user.seed);
          for (const code of user.codes) expect(JSON.stringify(one)).not.toContain(code);
        }
      } finally {
        await retireUser(request, api, user.id);
      }
    });
  });

  test('the MFA settings have their defaults and bounds', async ({ request }) => {
    const api = adminForMutation();
    const operator = platformForMutation();
    // C10: the guessing limits are platform scope and `platform` exposure (p1/04: only a platform
    // admin reads them, anyone else gets 404); the other three are tenant-settable, `admin` exposure.
    const guessing: Record<string, number> = {
      'identity.mfa.totp.skew-steps': 1,
      'identity.mfa.max-failures': 5,
      'identity.mfa.lock-seconds': 300,
      'identity.mfa.lock-max-seconds': 86400,
    };
    const tenantSettable: Record<string, number> = {
      'identity.mfa.lock-notice-interval-seconds': 86400,
      'identity.mfa.recovery-codes': 10,
      'identity.mfa.reset-max-auth-age-seconds': 900,
    };
    for (const [key, value] of Object.entries(guessing)) {
      const read = await readSetting(request, operator, key);
      expect(read.status, `${key}: ${show(read)}`).toBe(200);
      expect(attributesOf(read).value, key).toBe(value);
      const hidden = await readSetting(request, api, key);
      expect(hidden.status, `${key} as the tenant admin: ${show(hidden)}`).toBe(404);
    }
    for (const [key, value] of Object.entries(tenantSettable)) {
      const read = await readSetting(request, api, key);
      expect(read.status, `${key}: ${show(read)}`).toBe(200);
      expect(attributesOf(read).value, key).toBe(value);
    }
    const write = (caller: ApiClient, key: string, value: number) => call(request, caller, 'POST', '/api/admin/setting-values', {
      data: { type: 'setting-values', attributes: { key, scope: 'tenant', value } },
    });
    // C10: the guessing limits are platform scope only, even for the platform admin; the tenant
    // admin cannot write them either: to it the key is hidden, so its write is 404 like its read
    // (nothing is stored, so nothing to clean up)
    for (const [key, value] of Object.entries(guessing)) {
      const refused = await write(operator, key, value);
      expect(refused.status, `${key}: ${show(refused)}`).toBe(400);
      expect(errorCodes(refused), key).toContain('SCOPE_NOT_ALLOWED');
      const hidden = await write(api, key, value);
      expect(hidden.status, `${key} as the tenant admin: ${show(hidden)}`).toBe(404);
    }
    // out of bounds is refused (nothing is stored, so nothing to clean up)
    for (const [key, value] of [
      ['identity.mfa.recovery-codes', 21], ['identity.mfa.recovery-codes', 4],
      ['identity.mfa.lock-notice-interval-seconds', 60], ['identity.mfa.reset-max-auth-age-seconds', 3601],
    ] as const) {
      const refused = await write(api, key, value);
      expect(refused.status, `${key}=${value}: ${show(refused)}`).toBe(400);
    }
  });

  test('the record action and the rule editor are seeded', async ({ request }) => {
    const api = adminForMutation();
    // C13, C14
    for (const name of ['core.users.mfa', 'core.auth-methods.mfa-rule']) {
      const found = await call(request, api, 'GET', `/api/components?filter[key][eq]=${encodeURIComponent(name)}`);
      expect(found.status, show(found)).toBe(200);
      expect(Array.isArray(found.body.data) ? found.body.data.length : 0, name).toBe(1);
    }
    const detail = await call(request, api, 'GET', `/api/ui-views?filter[name][eq]=core.users.detail`);
    expect(JSON.stringify(detail.body)).toContain('core.users.mfa');
    for (const view of ['core.auth-methods.new', 'core.auth-methods.edit']) {
      const read = await call(request, api, 'GET', `/api/ui-views?filter[name][eq]=${view}`);
      expect(JSON.stringify(read.body), view).toContain('core.auth-methods.mfa-rule');
    }
  });
});

