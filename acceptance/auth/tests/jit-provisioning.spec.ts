/**
 * P5/07 JIT provisioning (specs/p5/07-jit-provisioning.md §6): the `provisioning` member of
 * `oidc-providers`, a verified first federated sign-in that creates the user, the profile rules and
 * their default, `PENDING_ACTIVATION`, and reapply at each sign-in. HTTP through the edge; Keycloak
 * through KEYCLOAK_URL. Kelta Next only. Internal rules (core's route and its checks in order, the
 * receipt, the claims kn-identity sends) are kn-core and kn-identity integration tests.
 */
import { storedId } from '../../support/wire';
import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';
import { expectNoCode } from '../../support/no-code';
import { adminForMutation, Browser, createUser, retireUser, uniqueEmail, type TestUser } from '../support/auth';
import {
  auditWith, callbackUri, claims, failedNotice, federatedSignIn, identitiesOf, Keycloak, needsKeycloak, provider, redeem,
  type IdpUser, type Provider, type ProviderOptions, type Realm,
} from '../support/federation';
import {
  created, group, groupsClaim, join, leave, nestedClaim, profileId, profileOf, provisioning, seatLimit, usersWith,
} from '../support/provisioning';
import {
  api, attrs, changeRow, codes, createRow, dropRow, exportedTree, jsonapi, patchRow, planTree, pointers, rowBy, show, unique, Undo,
  type Json,
} from '../support/sign-in';
import { forSlice } from '../support/slices';
import { observeFederatedRefusal } from '../support/refused-federation';

const TYPE = 'oidc-providers';

test.describe.configure({ mode: 'default' });

test.describe('P5.07 JIT provisioning', forSlice('p5/07'), () => {
  const undo = new Undo();
  test.beforeEach(() => { needsKeycloak(); });
  test.afterEach(async () => { await undo.run(); });

  async function idp(playwright: PlaywrightWorkerArgs['playwright']): Promise<{ kc: Keycloak; realm: Realm }> {
    const kc = await Keycloak.open(playwright);
    undo.add(() => kc.dispose());
    const realm = await kc.realm(callbackUri('*'));
    undo.add(() => kc.dropRealm(realm));
    await groupsClaim(kc, realm);
    return { kc, realm };
  }

  async function browser(playwright: PlaywrightWorkerArgs['playwright']): Promise<Browser> {
    const b = await Browser.open(playwright);
    undo.add(() => b.dispose());
    return b;
  }

  /** Keycloak with the groups claim, a provider with `provisioning`, and an IdP account with a new verified email. */
  async function setup(
    playwright: PlaywrightWorkerArgs['playwright'], request: APIRequestContext, value: Json | null, options: ProviderOptions = {},
  ) {
    const { kc, realm } = await idp(playwright);
    const p = await provider(request, undo, realm, { linkRule: 'verified-email', ...options, attributes: { provisioning: value } });
    const email = uniqueEmail('acc-p507');
    const account = await kc.user(realm, email, true);
    return { kc, realm, p, email, account };
  }

  async function signsIn(playwright: PlaywrightWorkerArgs['playwright'], kc: Keycloak, p: Provider, account: IdpUser) {
    return federatedSignIn(await browser(playwright), kc, p.method, account);
  }

  async function keltaUser(request: APIRequestContext, profile = 'Standard User'): Promise<TestUser> {
    const client = adminForMutation();
    const user = await createUser(request, client, profile);
    undo.add(() => retireUser(request, client, user.id));
    return user;
  }

  function pendingNotice(page: { text: string }): boolean {
    return /<[^>]*\bid="federation-pending"/.test(page.text);
  }

  // -------------------------------------------------------------------------------------------
  // The provider member
  // -------------------------------------------------------------------------------------------

  test.describe('config', () => {
    test('provisioning round-trips through the config tree and is an access step', async ({ playwright, request }) => {
      const value = provisioning({ reapply: true });
      const { p } = await setup(playwright, request, value);
      const tree = await exportedTree(request);
      const item = tree.find((file) => file.path.includes(TYPE) && file.content.includes(p.name));
      expect(item, `the tree holds ${p.name}`).toBeDefined();
      expect((JSON.parse(String(item?.content)) as Json).provisioning).toMatchObject({ create: true, emailDomains: ['example.com'], reapply: true });
      const files = tree.map((file) => (file === item
        ? { ...file, content: JSON.stringify({ ...(JSON.parse(file.content) as Json), provisioning: { ...value, create: false } }) }
        : file));
      const plan = await planTree(request, files);
      expect(plan.status, show(plan)).toBe(200);
      const access = attrs(plan.body.data as Json).access;
      expect(JSON.stringify(Array.isArray(access) ? access : []), 'provisioning is an access attribute').toContain(TYPE);
    });

    test('provisioning off keeps no-account', async ({ playwright, request }) => {
      for (const value of [null, provisioning({ create: false })]) {
        const { kc, p, email, account } = await setup(playwright, request, value);
        const run = await observeFederatedRefusal(() => signsIn(playwright, kc, p, account), async (attempt) => {
          expectNoCode(attempt.code, 'provisioning is off');
          expect(await usersWith(request, email), 'no user is created by any attempt').toEqual([]);
        });
        expect(run.callback.status).toBe(200);
        expect(failedNotice(run.callback)).toBe(true);
        await auditWith(request, 'sign-in.failed', { reason: 'no-account', provider: p.name });
      }
    });

    test('malformed provisioning is refused', async ({ playwright, request }) => {
      const { realm } = await idp(playwright);
      const p = await provider(request, undo, realm, { noMethod: true });
      const cases: Json[] = [
        provisioning({ emailDomains: undefined }),
        provisioning({ emailDomains: ['*.example.com'] }),
        provisioning({ emailDomains: ['Example.COM'] }),
        provisioning({ status: 'INACTIVE' }),
        provisioning({ require: [{ claim: 'hd', oneOf: ['example.com'] }] }),
        provisioning({ profile: { rules: [{ claim: '/groups', oneOf: [], profile: 'Standard User' }], default: null } }),
        provisioning({ profile: { rules: [], default: unique('no-such-profile') } }),
        provisioning({ profile: { rules: [], default: 'Guest' } }),
        provisioning({ attributes: { email: '/email' } }),
        provisioning({ attributes: { userType: '/kind' } }),
        provisioning({ reapply: undefined }),
      ];
      for (const value of cases) {
        const reply = await api(request, 'PATCH', `/api/${TYPE}/${p.id}`, jsonapi(TYPE, { provisioning: value }, p.id));
        expect(reply.status, `${JSON.stringify(value)}: ${show(reply)}`).toBe(400);
        expect(pointers(reply).some((ptr) => ptr.startsWith('/data/attributes/provisioning')), JSON.stringify(value)).toBe(true);
      }
      const required = await api(request, 'PATCH', `/api/${TYPE}/${p.id}`, jsonapi(TYPE, { provisioning: provisioning({ emailDomains: undefined }) }, p.id));
      expect(codes(required)).toContain('OIDC_PROVIDER_PROVISIONING_DOMAINS');
      const guest = await api(request, 'PATCH', `/api/${TYPE}/${p.id}`, jsonapi(TYPE, { provisioning: provisioning({ profile: { rules: [], default: 'Guest' } }) }, p.id));
      expect(codes(guest)).toContain('OIDC_PROVIDER_PROFILE_NOT_ASSIGNABLE');
    });

    test('a profile a rule names cannot be deleted', async ({ playwright, request }) => {
      const name = unique('acc-p507-profile');
      const id = await createRow(request, 'profiles', { name, description: 'p5/07 acceptance' });
      undo.add(() => dropRow(request, 'profiles', id));
      await setup(playwright, request, provisioning({ profile: { rules: [{ claim: '/groups', oneOf: ['x'], profile: name }], default: null } }));
      const refused = await api(request, 'DELETE', `/api/profiles/${id}`);
      expect(refused.status, show(refused)).toBe(409);
      expect(codes(refused)).toContain('IN_USE');
    });
  });

  // -------------------------------------------------------------------------------------------
  // Create
  // -------------------------------------------------------------------------------------------

  test.describe('create', () => {
    test('a first sign-in creates an ACTIVE user from the claims and signs in', async ({ playwright, request }) => {
      const { kc, p, email, account } = await setup(playwright, request, provisioning());
      const run = await signsIn(playwright, kc, p, account);
      expect(run.code, `a code; the callback answered ${run.callback.status}: ${run.callback.text.slice(0, 200)}`).not.toBeNull();
      const user = await created(request, undo, email);
      expect(attrs(user)).toMatchObject({ email, status: 'ACTIVE', userType: 'INTERNAL', firstName: 'Acceptance', lastName: 'Federated', loginCount: 1 });
      expect(attrs(user).lastLoginAt).toBeTruthy();
      expect(profileOf(user)).toBe(await profileId(request, 'Minimum Access'));
      const token = claims(String((await redeem(request, run.code as URL, run.start.auth.verifier)).access_token));
      expect(token.sub).toBe(storedId('usr', String(user.id)));
      const mailpit = process.env.MAILPIT_URL;
      if (mailpit !== undefined && mailpit !== '') {
        const search = await request.get(`${mailpit.replace(/\/+$/, '')}/api/v1/search?query=${encodeURIComponent(`to:${email}`)}`, { failOnStatusCode: false });
        if (search.ok()) expect(((await search.json()) as Json).messages_count ?? 0, 'no invite mail').toBe(0);
      }
    });

    test('the created identity is linked by jit', async ({ playwright, request }) => {
      const { kc, p, email, account } = await setup(playwright, request, provisioning());
      expect((await signsIn(playwright, kc, p, account)).code).not.toBeNull();
      const user = await created(request, undo, email);
      expect((await identitiesOf(request, String(user.id))).map(attrs)).toEqual([
        expect.objectContaining({ provider: p.name, linkedVia: 'jit', emailAtLink: email }),
      ]);
    });

    test('a second sign-in reuses the user', async ({ playwright, request }) => {
      const { kc, p, email, account } = await setup(playwright, request, provisioning());
      expect((await signsIn(playwright, kc, p, account)).code).not.toBeNull();
      const first = await created(request, undo, email);
      const again = await signsIn(playwright, kc, p, account);
      expect(again.code).not.toBeNull();
      expect(claims(String((await redeem(request, again.code as URL, again.start.auth.verifier)).access_token)).sub).toBe(storedId('usr', String(first.id)));
      expect(await usersWith(request, email)).toHaveLength(1);
    });

    test('an email outside emailDomains is not provisioned', async ({ playwright, request }) => {
      const { kc, realm, p } = await setup(playwright, request, provisioning({ emailDomains: ['example.org'] }));
      const email = uniqueEmail('acc-p507-domain');
      const account = await kc.user(realm, email, true);
      const run = await signsIn(playwright, kc, p, account);
      expectNoCode(run.code);
      expect(failedNotice(run.callback)).toBe(true);
      expect(await usersWith(request, email)).toEqual([]);
      await auditWith(request, 'sign-in.failed', { reason: 'provisioning-not-allowed', code: 'PROVISIONING_DOMAIN', provider: p.name });
    });

    test('a require condition that fails is not provisioned', async ({ playwright, request }) => {
      const { kc, p, email, account } = await setup(playwright, request, provisioning({ require: [{ claim: '/groups', oneOf: ['kelta-staff'] }] }));
      const run = await signsIn(playwright, kc, p, account);
      expect(run.code, 'the account is in no group').toBeNull();
      expect(await usersWith(request, email)).toEqual([]);
      await auditWith(request, 'sign-in.failed', { reason: 'provisioning-not-allowed', code: 'PROVISIONING_CONDITION', claim: '/groups', provider: p.name });
    });

    test('an unverified email is never provisioned', async ({ playwright, request }) => {
      const { kc, realm, p } = await setup(playwright, request, provisioning());
      const email = uniqueEmail('acc-p507-unverified');
      const account = await kc.user(realm, email, false);
      const run = await signsIn(playwright, kc, p, account);
      expectNoCode(run.code);
      expect(await usersWith(request, email)).toEqual([]);
      await auditWith(request, 'sign-in.failed', { reason: 'email-unverified', provider: p.name });
    });

    test("an existing user is linked by p5/06's rules, never duplicated", async ({ playwright, request }) => {
      for (const linkRule of ['verified-email', 'never'] as const) {
        const { kc, realm, p } = await setup(playwright, request, provisioning(), { linkRule });
        const user = await keltaUser(request);
        const account = await kc.user(realm, user.email, true);
        const run = await signsIn(playwright, kc, p, account);
        expect(run.code !== null, linkRule).toBe(linkRule === 'verified-email');
        expect(await usersWith(request, user.email), linkRule).toHaveLength(1);
        const links = (await identitiesOf(request, user.id)).map(attrs);
        expect(links.map((link) => link.linkedVia), linkRule).toEqual(linkRule === 'verified-email' ? ['verified-email'] : []);
      }
    });

    test("an inactive user's email is a conflict", async ({ playwright, request }) => {
      const { kc, realm, p } = await setup(playwright, request, provisioning());
      const user = await keltaUser(request);
      const row = await rowBy(request, 'users', 'email', user.email);
      undo.add(await changeRow(request, 'users', row as Json, { status: 'INACTIVE' }));
      const account = await kc.user(realm, user.email, true);
      const run = await signsIn(playwright, kc, p, account);
      expectNoCode(run.code);
      expect(await usersWith(request, user.email)).toHaveLength(1);
      await auditWith(request, 'sign-in.failed', { reason: 'provisioning-conflict', provider: p.name });
    });

    test('an absent claim leaves the attribute unset and never clears it', async ({ playwright, request }) => {
      const { kc, p, email, account } = await setup(playwright, request, provisioning({
        attributes: { firstName: '/given_name', lastName: '/no_such_claim' }, reapply: true,
      }));
      expect((await signsIn(playwright, kc, p, account)).code).not.toBeNull();
      const user = await created(request, undo, email);
      expect(attrs(user).firstName).toBe('Acceptance');
      expect(attrs(user).lastName ?? null).toBeNull();
      const provider = await rowBy(request, TYPE, 'name', p.name);
      undo.add(await changeRow(request, TYPE, provider as Json, {
        provisioning: provisioning({ attributes: { firstName: '/no_such_claim' }, reapply: true }),
      }));
      expect((await signsIn(playwright, kc, p, account)).code).not.toBeNull();
      expect(attrs((await rowBy(request, 'users', 'email', email)) as Json).firstName, 'silence never clears').toBe('Acceptance');
    });

    test('the seat quota refuses a created user', async ({ playwright, request }) => {
      const { kc, p, email, account } = await setup(playwright, request, provisioning());
      const restore = await seatLimit(request, 0);
      test.skip(restore === null, 'needs PLATFORM_TOKEN: quota.max-users is a protected setting');
      undo.add(restore as () => Promise<void>);
      const run = await signsIn(playwright, kc, p, account);
      expectNoCode(run.code);
      expect(await usersWith(request, email)).toEqual([]);
      await auditWith(request, 'sign-in.failed', { reason: 'provisioning-refused', code: 'QUOTA_EXCEEDED', provider: p.name });
    });
  });

  // -------------------------------------------------------------------------------------------
  // Profile rules
  // -------------------------------------------------------------------------------------------

  test.describe('rules', () => {
    test('the first rule that holds names the profile', async ({ playwright, request }) => {
      const { kc, realm, p, email, account } = await setup(playwright, request, provisioning({
        profile: {
          rules: [
            { claim: '/groups', oneOf: ['acc-readers'], profile: 'Read Only' },
            { claim: '/groups', oneOf: ['acc-staff', 'acc-other'], profile: 'Standard User' },
          ],
          default: 'Minimum Access',
        },
      }));
      await join(kc, realm, account, await group(kc, realm, 'acc-staff'));
      await join(kc, realm, account, await group(kc, realm, 'acc-readers'));
      expect((await signsIn(playwright, kc, p, account)).code).not.toBeNull();
      expect(profileOf(await created(request, undo, email)), 'the first rule wins, in the admin\'s order').toBe(await profileId(request, 'Read Only'));
    });

    test('a nested claim pointer selects the claim', async ({ playwright, request }) => {
      const { kc, realm, p, email, account } = await setup(playwright, request, provisioning({
        profile: { rules: [{ claim: '/org/unit', oneOf: ['sales'], profile: 'Standard User' }], default: null },
      }));
      await nestedClaim(kc, realm, 'sales');
      expect((await signsIn(playwright, kc, p, account)).code).not.toBeNull();
      expect(profileOf(await created(request, undo, email))).toBe(await profileId(request, 'Standard User'));
    });

    test('no rule holding gives the default profile', async ({ playwright, request }) => {
      const { kc, realm, p, email, account } = await setup(playwright, request, provisioning({
        profile: { rules: [{ claim: '/groups', oneOf: ['acc-admins'], profile: 'Standard User' }], default: 'Read Only' },
      }));
      await join(kc, realm, account, await group(kc, realm, 'acc-elsewhere'));
      expect((await signsIn(playwright, kc, p, account)).code).not.toBeNull();
      const user = await created(request, undo, email);
      expect(attrs(user).status).toBe('ACTIVE');
      expect(profileOf(user)).toBe(await profileId(request, 'Read Only'));
    });
  });

  // -------------------------------------------------------------------------------------------
  // PENDING_ACTIVATION
  // -------------------------------------------------------------------------------------------

  test.describe('pending', () => {
    test('status PENDING_ACTIVATION creates a pending user who waits for an admin', async ({ playwright, request }) => {
      const { kc, p, email, account } = await setup(playwright, request, provisioning({ status: 'PENDING_ACTIVATION' }));
      const run = await signsIn(playwright, kc, p, account);
      expectNoCode(run.code);
      expect(run.callback.status).toBe(200);
      expect(pendingNotice(run.callback), 'the pending notice').toBe(true);
      const user = await created(request, undo, email);
      expect(attrs(user).status).toBe('PENDING_ACTIVATION');
      expect(profileOf(user)).toBe(await profileId(request, 'Minimum Access'));
      expect((await identitiesOf(request, String(user.id))).map((link) => attrs(link).linkedVia)).toEqual(['jit']);
      await auditWith(request, 'sign-in.failed', { reason: 'pending-activation', provider: p.name }, String(user.id));
      const again = await signsIn(playwright, kc, p, account);
      expect(again.code, 'still pending').toBeNull();
      expect(pendingNotice(again.callback)).toBe(true);
      expect(await usersWith(request, email)).toHaveLength(1);
    });

    test('no mapped profile and no default creates a pending user without a profile', async ({ playwright, request }) => {
      const { kc, p, email, account } = await setup(playwright, request, provisioning({
        profile: { rules: [{ claim: '/groups', oneOf: ['acc-admins'], profile: 'Standard User' }], default: null },
      }));
      const run = await signsIn(playwright, kc, p, account);
      expectNoCode(run.code);
      expect(pendingNotice(run.callback)).toBe(true);
      const user = await created(request, undo, email);
      expect(attrs(user).status).toBe('PENDING_ACTIVATION');
      expect(profileOf(user)).toBeNull();
    });

    test('an activated user signs in by the link', async ({ playwright, request }) => {
      const { kc, p, email, account } = await setup(playwright, request, provisioning({ status: 'PENDING_ACTIVATION' }));
      expectNoCode((await signsIn(playwright, kc, p, account)).code);
      const user = await created(request, undo, email);
      const activated = await patchRow(request, 'users', String(user.id), { status: 'ACTIVE' });
      expect(activated.status, show(activated)).toBe(200);
      const run = await signsIn(playwright, kc, p, account);
      expect(run.code).not.toBeNull();
      expect(claims(String((await redeem(request, run.code as URL, run.start.auth.verifier)).access_token)).sub).toBe(storedId('usr', String(user.id)));
    });
  });

  // -------------------------------------------------------------------------------------------
  // Reapply
  // -------------------------------------------------------------------------------------------

  test.describe('reapply', () => {
    const rules = { rules: [{ claim: '/groups', oneOf: ['acc-staff'], profile: 'Standard User' }], default: 'Read Only' };

    test('a group change at the IdP changes the profile at the next sign-in', async ({ playwright, request }) => {
      const { kc, realm, p, email, account } = await setup(playwright, request, provisioning({ profile: rules, reapply: true }));
      const staff = await group(kc, realm, 'acc-staff');
      await join(kc, realm, account, staff);
      expect((await signsIn(playwright, kc, p, account)).code).not.toBeNull();
      const user = await created(request, undo, email);
      expect(profileOf(user)).toBe(await profileId(request, 'Standard User'));
      await leave(kc, realm, account, staff);
      expect((await signsIn(playwright, kc, p, account)).code).not.toBeNull();
      expect(profileOf((await rowBy(request, 'users', 'email', email)) as Json)).toBe(await profileId(request, 'Read Only'));
      await auditWith(request, 'federated-user.remapped', { provider: p.name, toProfile: 'Read Only', fromProfile: 'Standard User' }, String(user.id));
    });

    test('reapply also follows a user the provider did not create', async ({ playwright, request }) => {
      const { kc, realm, p } = await setup(playwright, request, provisioning({ profile: rules, reapply: true }));
      const user = await keltaUser(request, 'Standard User');
      const account = await kc.user(realm, user.email, true);
      expect((await signsIn(playwright, kc, p, account)).code, 'linked by verified-email, then reapplied').not.toBeNull();
      expect(profileOf((await rowBy(request, 'users', 'email', user.email)) as Json)).toBe(await profileId(request, 'Read Only'));
    });

    test('a sign-in whose claims map no profile is refused and changes nothing', async ({ playwright, request }) => {
      const { kc, realm, p, email, account } = await setup(playwright, request, provisioning({ profile: { ...rules, default: null }, reapply: true }));
      const staff = await group(kc, realm, 'acc-staff');
      await join(kc, realm, account, staff);
      expect((await signsIn(playwright, kc, p, account)).code).not.toBeNull();
      const user = await created(request, undo, email);
      await leave(kc, realm, account, staff);
      const run = await signsIn(playwright, kc, p, account);
      expectNoCode(run.code);
      expect(failedNotice(run.callback)).toBe(true);
      expect(profileOf((await rowBy(request, 'users', 'email', email)) as Json), 'unchanged').toBe(await profileId(request, 'Standard User'));
      await auditWith(request, 'sign-in.failed', { reason: 'profile-unmapped', provider: p.name }, String(user.id));
    });

    test('reapply off leaves the user as it is', async ({ playwright, request }) => {
      const { kc, realm, p, email, account } = await setup(playwright, request, provisioning({ profile: rules, reapply: false }));
      const staff = await group(kc, realm, 'acc-staff');
      await join(kc, realm, account, staff);
      expect((await signsIn(playwright, kc, p, account)).code).not.toBeNull();
      await created(request, undo, email);
      await leave(kc, realm, account, staff);
      expect((await signsIn(playwright, kc, p, account)).code).not.toBeNull();
      expect(profileOf((await rowBy(request, 'users', 'email', email)) as Json)).toBe(await profileId(request, 'Standard User'));
    });

    test('a user made inactive is not signed in or reapplied', async ({ playwright, request }) => {
      const { kc, realm, p, email, account } = await setup(playwright, request, provisioning({ profile: rules, reapply: true }));
      const staff = await group(kc, realm, 'acc-staff');
      await join(kc, realm, account, staff);
      expect((await signsIn(playwright, kc, p, account)).code).not.toBeNull();
      const user = await created(request, undo, email);
      const off = await patchRow(request, 'users', String(user.id), { status: 'INACTIVE' });
      expect(off.status, show(off)).toBe(200);
      await leave(kc, realm, account, staff);
      const run = await signsIn(playwright, kc, p, account);
      expectNoCode(run.code);
      expect(profileOf((await rowBy(request, 'users', 'email', email)) as Json), 'not reapplied').toBe(await profileId(request, 'Standard User'));
      await auditWith(request, 'sign-in.failed', { reason: 'user-not-active', provider: p.name }, String(user.id));
    });
  });

  // -------------------------------------------------------------------------------------------
  // Audit
  // -------------------------------------------------------------------------------------------

  test.describe('audit', () => {
    test('each provisioning outcome is audited without claims', async ({ playwright, request }) => {
      const { kc, realm, p, email, account } = await setup(playwright, request, provisioning({
        profile: { rules: [{ claim: '/groups', oneOf: ['acc-staff'], profile: 'Standard User' }], default: 'Read Only' }, reapply: true,
      }));
      const staff = await group(kc, realm, 'acc-staff');
      await join(kc, realm, account, staff);
      expect((await signsIn(playwright, kc, p, account)).code).not.toBeNull();
      const user = String((await created(request, undo, email)).id);
      const made = await auditWith(request, 'federated-user.provisioned', { provider: p.name, status: 'ACTIVE', profile: 'Standard User' }, user);
      await auditWith(request, 'sign-in.succeeded', { method: 'federation', provider: p.name, provisioned: 'created' }, user);
      await auditWith(request, 'federated-identity.linked', { via: 'jit', provider: p.name }, user);
      await leave(kc, realm, account, staff);
      expect((await signsIn(playwright, kc, p, account)).code).not.toBeNull();
      const remapped = await auditWith(request, 'federated-user.remapped', { provider: p.name, toProfile: 'Read Only' }, user);
      await auditWith(request, 'sign-in.succeeded', { method: 'federation', provider: p.name, provisioned: 'updated' }, user);
      for (const entry of [made, remapped]) {
        const text = JSON.stringify(entry.details);
        expect(text).not.toContain(email);
        expect(text).not.toContain('acc-staff');
        expect(text).not.toContain(account.id);
        expect(text).not.toContain('Acceptance');
      }
    });
  });
});
