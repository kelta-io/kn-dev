/**
 * P4.02 service principals and signed calls (kn-dev specs/p4/02-service-principals.md §6).
 *
 * Kelta Next only. The module JWKS, the signing-key routes and the principal grant's refusals need
 * slice p4/02 alone. The cases marked † in the spec also need an installed module and its calls:
 * they skip until slice p4/03 is built, and drive support/installs.ts, whose install helpers slice
 * 03's implementer fills from its spec. Each † case checks the calls the module fixture received
 * with the reference verifier (support/module-call.ts), one check (M1–M12) at a time.
 *
 * One worker runs the file in order (playwright.config.ts). The rotation cases come last: they
 * change the ring every other case reads.
 */
import { storedId } from '../../support/wire';
import { expect, test } from '../support/test';
import {
  admin,
  anonymous,
  call,
  create,
  errorsOf,
  expectError,
  isRecord,
  member,
  need,
  platformAdmin,
  resourceOf,
  resourcesOf,
  show,
  sleep,
  uniqueName,
  until,
  update,
  type Client,
  type Resource,
} from '../support/api';
import {
  baseUrlOf,
  installFixtureModule,
  setInstallEnabled,
  uninstallModule,
  verifyingModule,
  type FixtureInstall,
} from '../support/installs';
import {
  CALL_TYP,
  MAX_LIFETIME_SECONDS,
  SKEW_SECONDS,
  assertionOf,
  claimsOf,
  jwksUrl,
  moduleIssuer,
  principalTokenOf,
  readJwks,
  replay,
  thumbprint,
  verifyCall,
  type ReceivedCall,
  type VerifierContext,
} from '../support/module-call';
import type { ModuleFixture, RecordedRequest } from '../support/module-fixture.mjs';
import {
  awaitSignedCalls,
  dropScratch,
  kidIn,
  oidcIssuer,
  principalClient,
  realtimeHandshake,
  rotate,
  scratchCollection,
  signedCalls,
  signingKeys,
  tenantSlug,
  type Scratch,
} from '../support/principals';
import { registerSecret } from '../support/run-secrets';
import { forSlice, sliceBuilt } from '../support/slices';

const NEEDS_INSTALL = 'needs an installed module and its calls: runs when p4/03 lands';
const JWK_MEMBERS = ['alg', 'crv', 'kid', 'kty', 'use', 'x', 'y'];
const PRIVATE_MEMBERS = ['d', 'p', 'q', 'dp', 'dq', 'qi', 'k', 'envelope', 'privateJwk', 'privateKey', 'pkcs8'];

function inDays(days: number): string {
  return new Date(Date.now() + days * 86_400_000).toISOString();
}

function kidsOf(keys: readonly object[]): string[] {
  return keys.map((key) => String((key as Record<string, unknown>).kid));
}

/** The JWKS as a list of kids, read until `accept` holds (replicas reload on the broadcast, C4). */
async function jwksKidsUntil(
  request: Parameters<typeof readJwks>[0],
  accept: (kids: string[]) => boolean,
): Promise<string[]> {
  const read = await until(() => readJwks(request), (jwks) => jwks.status === 200 && accept(kidsOf(jwks.keys)), 30_000);
  expect(read.status).toBe(200);
  return kidsOf(read.keys);
}

/** What a module served from `install.space` knows (M5, M6), at `received`'s arrival time. */
async function contextFor(
  request: Parameters<typeof readJwks>[0],
  fixture: ModuleFixture,
  install: FixtureInstall,
  received?: RecordedRequest,
  seen?: Set<string>,
): Promise<VerifierContext> {
  const jwks = await readJwks(request);
  expect(jwks.status).toBe(200);
  return {
    issuer: moduleIssuer(),
    audience: baseUrlOf(install.space),
    origin: fixture.origin,
    keys: jwks.keys,
    now: received === undefined ? undefined : Math.floor(received.at / 1000),
    seen,
  };
}

function expectCheck(verdict: ReturnType<typeof verifyCall>, check: string, what: string): void {
  expect(verdict.ok, `${what}: ${JSON.stringify(verdict)}`).toBe(false);
  if (!verdict.ok) expect(verdict.check, `${what}: ${verdict.reason}`).toBe(check);
}

/** The newest signed call's principal token, registered as a run secret. */
function latestToken(calls: readonly RecordedRequest[]): string {
  const token = principalTokenOf(calls[calls.length - 1]);
  expect(token, 'Kn-Access-Token on the call').not.toBeNull();
  return registerSecret(token as string);
}

function createdByOf(record: Resource): unknown {
  const relationship = record.relationships?.createdBy?.data;
  if (isRecord(relationship)) return relationship.id;
  return record.attributes.createdBy;
}

async function installWith(
  request: Parameters<typeof readJwks>[0],
  fixture: ModuleFixture,
  label: string,
  grants: Parameters<typeof installFixtureModule>[3]['grants'],
  client: Client = admin,
): Promise<FixtureInstall> {
  const space = fixture.space(label);
  return installFixtureModule(request, client, fixture, { space, grants, onCall: verifyingModule(fixture, space) });
}

/** The principal's profile id, from the user resource's `profileId` relationship. */
function profileIdOf(user: Resource): string {
  const profileData = user.relationships?.profileId?.data;
  expect(isRecord(profileData), 'the principal has a profile').toBe(true);
  return String((profileData as Record<string, unknown>).id);
}

/** `client`, in the principal's own tenant, cannot edit or delete the principal or its profile. */
async function refusesEdits(
  request: Parameters<typeof readJwks>[0],
  client: Client,
  principalId: string,
  profileId: string,
): Promise<void> {
  expectError(
    await update(request, client, `/api/users/${principalId}`, 'users', principalId, { firstName: 'x' }),
    403,
    'MANAGED_BY_MODULE',
  );
  expectError(await call(request, client, 'DELETE', `/api/users/${principalId}`), 403, 'MANAGED_BY_MODULE');
  expectError(
    await update(request, client, `/api/profiles/${profileId}`, 'profiles', profileId, { description: 'x' }),
    403,
    'MANAGED_BY_MODULE',
  );
  expectError(await call(request, client, 'DELETE', `/api/profiles/${profileId}`), 403, 'MANAGED_BY_MODULE');
}

test.describe('P4.02 service principals and signed calls', forSlice('p4/02'), () => {
  test("the module JWKS serves the module-call ring's public ES256 keys and nothing else", async ({ request }) => {
    // spec R2, C6
    const jwks = await readJwks(request);
    expect(jwks.status).toBe(200);
    expect(jwks.headers['content-type']).toMatch(/^application\/jwk-set\+json\b/);
    // next and current always; previous once a rotation has run
    expect(jwks.keys.length).toBeGreaterThanOrEqual(2);
    expect(jwks.keys.length).toBeLessThanOrEqual(3);
    for (const key of jwks.keys) {
      expect(Object.keys(key).sort()).toEqual(JWK_MEMBERS);
      expect(key).toMatchObject({ kty: 'EC', crv: 'P-256', use: 'sig', alg: 'ES256' });
      expect((key as { kid?: unknown }).kid).toBe(thumbprint(key));
    }
    expect(new Set(kidsOf(jwks.keys)).size).toBe(jwks.keys.length);
    // public: no credential, and a credential changes nothing
    const withToken = await readJwks(request, { Authorization: `Bearer ${registerSecret(admin.token ?? '')}` });
    expect(withToken.status).toBe(200);
    expect(kidsOf(withToken.keys).sort()).toEqual(kidsOf(jwks.keys).sort());
  });

  test('the module JWKS is cacheable and answers 304 to its ETag', async ({ request }) => {
    // spec C6
    const jwks = await readJwks(request);
    expect(jwks.status).toBe(200);
    const etag = jwks.headers.etag;
    expect(etag, 'a strong ETag').toMatch(/^"[^"]+"$/);
    expect(jwks.headers['cache-control']).toMatch(/\bpublic\b/);
    expect(jwks.headers['cache-control']).toMatch(/\bmax-age=[1-9][0-9]*\b/);

    const again = await readJwks(request, { 'If-None-Match': etag });
    expect(again.status).toBe(304);
    expect(again.headers.etag).toBe(etag);

    const head = await request.head(jwksUrl(), { failOnStatusCode: false });
    expect(head.status()).toBe(200);
    expect(head.headers().etag).toBe(etag);
    expect(head.headers()['cache-control']).toBe(jwks.headers['cache-control']);
    expect(head.headers()['content-type']).toBe(jwks.headers['content-type']);
  });

  test('the platform admin lists both rings without private members', async ({ request }) => {
    // spec C1, C5
    const platform = need(platformAdmin, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN');
    const keys = await signingKeys(request, platform);
    for (const purpose of ['module-call', 'principal-grant'] as const) {
      const ring = keys.filter((key) => key.purpose === purpose);
      expect(ring.filter((key) => key.state === 'current'), `${purpose} current`).toHaveLength(1);
      expect(ring.filter((key) => key.state === 'next'), `${purpose} next`).toHaveLength(1);
      expect(ring.filter((key) => key.state === 'previous').length, `${purpose} previous`).toBeLessThanOrEqual(1);
    }
    for (const key of keys) {
      expect(key.kid).not.toBe('');
      for (const name of PRIVATE_MEMBERS) expect(key.attributes, `${key.kid} ${name}`).not.toHaveProperty(name);
      const jwk = key.attributes.publicJwk;
      expect(isRecord(jwk), `${key.kid} publicJwk`).toBe(true);
      if (isRecord(jwk)) {
        expect(Object.keys(jwk).sort()).toEqual(JWK_MEMBERS);
        expect(jwk.kid).toBe(key.kid);
      }
      const one = await call(request, platform, 'GET', `/api/admin/module-signing-keys/${key.id}`);
      expect(one.status, show(one)).toBe(200);
      expect(resourceOf(one).attributes.kid).toBe(key.kid);
    }
    // the JWKS is exactly the module-call ring; the principal-grant ring is never in it (C6, C19)
    const published = kidsOf((await readJwks(request)).keys).sort();
    const moduleCall = keys.filter((key) => key.purpose === 'module-call').map((key) => key.kid).sort();
    expect(published).toEqual(moduleCall);
    for (const key of keys.filter((entry) => entry.purpose === 'principal-grant')) {
      expect(published).not.toContain(key.kid);
    }
  });

  test("only a platform admin's session reaches the signing-key routes", async ({ request }) => {
    // spec C5, C18, C23: the platform-admin grant, and `session-only` (amr oidc)
    const rotation = { purpose: 'module-call', emergency: false, reason: 'refused' };
    expect((await call(request, anonymous, 'GET', '/api/admin/module-signing-keys')).status).toBe(401);
    expect((await call(request, admin, 'GET', '/api/admin/module-signing-keys')).status).toBe(403);
    expect((await call(request, admin, 'GET', '/api/admin/module-signing-key-rotations')).status).toBe(403);
    expect(
      (await create(request, admin, '/api/admin/module-signing-key-rotations', 'module-signing-key-rotations', rotation)).status,
    ).toBe(403);
    if (member !== null) expect((await call(request, member, 'GET', '/api/admin/module-signing-keys')).status).toBe(403);

    // the platform admin's own PAT is refused: the routes are session-only
    const platform = need(platformAdmin, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN for the PAT check');
    const minted = await create(request, platform, '/api/me/tokens', 'personal-access-tokens', {
      name: uniqueName('acc_p402'),
      expiresAt: inDays(1),
    });
    expect(minted.status, show(minted)).toBe(201);
    const pat = resourceOf(minted);
    const viaPat: Client = { label: 'platform admin PAT', base: platform.base, token: registerSecret(String(pat.attributes.token)) };
    try {
      expect((await call(request, viaPat, 'GET', '/api/admin/module-signing-keys')).status).toBe(403);
      expect(
        (await create(request, viaPat, '/api/admin/module-signing-key-rotations', 'module-signing-key-rotations', rotation)).status,
      ).toBe(403);
    } finally {
      await call(request, platform, 'DELETE', `/api/me/tokens/${pat.id}`);
    }
  });

  test('the principal grant is reachable neither through the edge nor at the public token endpoint', async ({ request }) => {
    // spec C19: the grant is on kn-identity's internal listener only
    const origin = new URL(admin.base).origin;
    const form = { grant_type: 'urn:ietf:params:oauth:grant-type:jwt-bearer', assertion: 'a.b.c' };
    for (const path of ['/internal/oauth2/token', '/internal/modules/principal-grant-jwks']) {
      const response = await request.fetch(`${origin}${path}`, {
        method: path.endsWith('token') ? 'POST' : 'GET',
        form: path.endsWith('token') ? form : undefined,
        failOnStatusCode: false,
      });
      expect(response.status(), `${path} through the edge`).toBe(404);
    }

    test.skip(oidcIssuer === null, 'the public token endpoint checks need OIDC_ISSUER');
    const issuer = oidcIssuer as string;
    const token = await request.post(`${issuer}/oauth2/token`, { form, failOnStatusCode: false });
    expect(token.status()).toBe(400);
    expect(((await token.json()) as { error?: unknown }).error).toBe('unsupported_grant_type');
    const discovery = await request.get(`${issuer}/.well-known/openid-configuration`, { failOnStatusCode: false });
    expect(discovery.status()).toBe(200);
    const grants = ((await discovery.json()) as { grant_types_supported?: unknown }).grant_types_supported;
    expect(Array.isArray(grants) ? grants : []).not.toContain(form.grant_type);
  });

  test.describe('with an installed module', () => {
    test.skip(!sliceBuilt('p4/03'), NEEDS_INSTALL);

    test('every call to the fixture module carries an assertion that verifies against the module JWKS', async ({
      request,
      moduleFixture,
    }) => {
      // spec R1, R4, C7–C11
      let install: FixtureInstall | null = null;
      try {
        install = await installWith(request, moduleFixture, 'p402-calls', []);
        await setInstallEnabled(request, admin, install, false);
        await setInstallEnabled(request, admin, install, true);
        const calls = await awaitSignedCalls(install.space, 2);
        const seen = new Set<string>();
        for (const received of calls) {
          const verdict = verifyCall(received, await contextFor(request, moduleFixture, install, received, seen));
          expect(verdict.ok, `${received.method} ${received.path}: ${JSON.stringify(verdict)}`).toBe(true);
          if (!verdict.ok) continue;
          expect(verdict.header.typ).toBe(CALL_TYP);
          expect(verdict.claims).toMatchObject({ sub: storedId('tmo', install.installId), tenant_slug: tenantSlug(admin.base), kpv: 2 });
          expect(typeof verdict.claims.tenant_id).toBe('string');
          const lifetime = Number(verdict.claims.exp) - Number(verdict.claims.iat);
          expect(lifetime).toBeGreaterThanOrEqual(10);
          expect(lifetime).toBeLessThanOrEqual(MAX_LIFETIME_SECONDS);
          // C11: nothing else identifies the platform or a user
          for (const header of ['cookie', 'kn-assertion', 'x-kn-internal-token', 'kn-internal-token']) {
            expect(received.headers, header).not.toHaveProperty(header);
          }
        }
        // a new jti per call (C12); the token rides on the calls that may use the API (C11), and the
        // disabled notice carries none
        expect(seen.size).toBe(calls.length);
        expect(calls.some((received) => principalTokenOf(received) !== null), 'a call with Kn-Access-Token').toBe(true);
        expect(calls.some((received) => principalTokenOf(received) === null), 'the disabled notice without one').toBe(true);
        // the module also refused none of them
        expect(moduleFixture.requests(install.space.prefix).length).toBeGreaterThanOrEqual(calls.length);
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test('a tampered body, method, path, query or bound header fails verification', async ({ request, moduleFixture }) => {
      // spec R3, C9, C10, M8–M10
      let install: FixtureInstall | null = null;
      try {
        install = await installWith(request, moduleFixture, 'p402-tamper', []);
        const calls = await awaitSignedCalls(install.space);
        const original = calls[calls.length - 1];
        const context = await contextFor(request, moduleFixture, install, original);
        expect(verifyCall(original, context).ok, 'the original verifies').toBe(true);

        const tampered: [string, string, ReceivedCall, boolean][] = [
          ['body', 'M10', { ...original, body: Buffer.concat([Buffer.from(original.body), Buffer.from(' ')]) }, true],
          ['method', 'M8', { ...original, method: original.method === 'POST' ? 'PUT' : 'POST' }, true],
          ['path', 'M9', { ...original, path: `${original.path.replace(/\/$/, '')}/other` }, false],
          ['query', 'M9', { ...original, query: original.query === '' ? '?tampered=1' : `${original.query}&tampered=1` }, true],
          // the bound headers (C8 hct, idk, ath; M10)
          ['idempotency key', 'M10', { ...original, headers: { ...original.headers, 'idempotency-key': `${original.headers['idempotency-key'] ?? ''}x` } }, true],
          ['content type', 'M10', { ...original, headers: { ...original.headers, 'content-type': 'text/plain' } }, true],
          ['token', 'M10', { ...original, headers: { ...original.headers, 'kn-access-token': 'a.b.c' } }, true],
        ];
        for (const [what, check, changed, replayable] of tampered) {
          expectCheck(verifyCall(changed, { ...context, seen: new Set() }), check, what);
          // the fixture module, sent the tampered call, refuses it (a path the module does not serve is a 404)
          if (replayable) expect(await replay(moduleFixture, changed), what).toBe(401);
        }
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test('an expired or replayed assertion is refused by the fixture module', async ({ request, moduleFixture }) => {
      // spec R3, C12, M7, M12
      let install: FixtureInstall | null = null;
      try {
        install = await installWith(request, moduleFixture, 'p402-expiry', []);
        const calls = await awaitSignedCalls(install.space);
        const original = calls[calls.length - 1];
        const claims = claimsOf(assertionOf(original) ?? '').claims;
        const jti = String(claims.jti);

        // replayed while live: the module admitted the jti once
        expectCheck(verifyCall(original, await contextFor(request, moduleFixture, install, original, new Set([jti]))), 'M12', 'replay');
        expect(await replay(moduleFixture, original), 'replay').toBe(401);

        // expired: past exp plus the module's skew
        const waitMs = (Number(claims.exp) + SKEW_SECONDS + 1) * 1000 - Date.now();
        if (waitMs > 0) await sleep(waitMs);
        expectCheck(verifyCall(original, { ...(await contextFor(request, moduleFixture, install)), seen: new Set() }), 'M7', 'expired');
        expect(await replay(moduleFixture, original), 'expired').toBe(401);
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test('the principal token is an access token for the SERVICE user and holds no human claims', async ({
      request,
      moduleFixture,
    }) => {
      // spec R5, C21
      let install: FixtureInstall | null = null;
      try {
        install = await installWith(request, moduleFixture, 'p402-token', []);
        const token = latestToken(await awaitSignedCalls(install.space));
        const { header, claims } = claimsOf(token);
        expect(header).toMatchObject({ typ: 'at+jwt', alg: 'RS256' });
        const slug = tenantSlug(admin.base);
        expect(claims).toMatchObject({
          sub: storedId('usr', install.principalId),
          client_id: 'kn-module-host',
          scope: [],
          user_type: 'SERVICE',
          auth_method: 'service',
        });
        expect(String(claims.iss)).toMatch(new RegExp(`/${slug}$`));
        if (oidcIssuer !== null) expect(claims.iss).toBe(oidcIssuer);
        expect(claims.aud).toEqual([`${String(claims.iss)}/api`]);
        for (const name of ['tenant_id', 'profile_id', 'profile_name', 'jti']) expect(claims, name).toHaveProperty(name);
        for (const name of ['email', 'email_verified', 'preferred_username', 'name', 'sid', 'nonce']) {
          expect(claims, name).not.toHaveProperty(name);
        }
        const lifetime = Number(claims.exp) - Number(claims.iat);
        expect(lifetime).toBeGreaterThanOrEqual(300);
        expect(lifetime).toBeLessThanOrEqual(3600);

        // the API reads the token as the principal
        const me = await call(request, principalClient(admin.base, token), 'GET', '/api/me');
        expect(me.status, show(me)).toBe(200);
        expect(resourceOf(me).id).toBe(install.principalId);
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test('the principal token reaches the public API with only the consented grants', async ({ request, moduleFixture }) => {
      // spec R7, R8, C15, C23
      let consented: Scratch | null = null;
      let withheld: Scratch | null = null;
      let install: FixtureInstall | null = null;
      try {
        consented = await scratchCollection(request, admin, { canRead: true, canCreate: true });
        withheld = await scratchCollection(request, admin);
        install = await installWith(request, moduleFixture, 'p402-grants', [
          { collection: consented.name, actions: ['read', 'create'] },
        ]);
        const principal = principalClient(admin.base, latestToken(await awaitSignedCalls(install.space)));

        const listed = await call(request, principal, 'GET', `/api/${consented.name}`);
        expect(listed.status, show(listed)).toBe(200);
        const created = await create(request, principal, `/api/${consented.name}`, consented.name, { label: 'by the module' });
        expect(created.status, show(created)).toBe(201);
        const record = resourceOf(created);
        // the principal writes as itself: owner and history name it
        expect(createdByOf(record)).toBe(install.principalId);

        // no edit or delete was consented
        expect((await update(request, principal, `/api/${consented.name}/${record.id}`, consented.name, record.id, { label: 'x' })).status).toBe(403);
        expect((await call(request, principal, 'DELETE', `/api/${consented.name}/${record.id}`)).status).toBe(403);
        // nothing on the other collection
        expect((await call(request, principal, 'GET', `/api/${withheld.name}`)).status).toBe(403);
        expect((await create(request, principal, `/api/${withheld.name}`, withheld.name, { label: 'x' })).status).toBe(403);
        // and no admin permission
        expect((await call(request, principal, 'GET', '/api/users')).status).toBe(403);
        expect(
          (await create(request, principal, '/api/collections', 'collections', { name: uniqueName('acc_p402'), displayName: 'x' })).status,
        ).toBe(403);
      } finally {
        await uninstallModule(request, admin, install);
        await dropScratch(request, admin, consented);
        await dropScratch(request, admin, withheld);
      }
    });

    test('a principal token cannot mint a PAT, reach a session-only route, open the realtime socket or read userinfo', async ({
      request,
      moduleFixture,
    }) => {
      // spec C18, C23
      let install: FixtureInstall | null = null;
      try {
        install = await installWith(request, moduleFixture, 'p402-limits', []);
        const token = latestToken(await awaitSignedCalls(install.space));
        const principal = principalClient(admin.base, token);

        const pat = await create(request, principal, '/api/me/tokens', 'personal-access-tokens', {
          name: uniqueName('acc_p402'),
          expiresAt: inDays(1),
        });
        expect(pat.status, show(pat)).toBe(403);
        // session-only routes refuse amr=service (kn_edge_core::policies::session_only_admits_oidc_only
        // isolates the policy; every session-only route also needs the platform-admin grant)
        expect((await call(request, principal, 'GET', '/api/admin/module-signing-keys')).status).toBe(403);
        expect((await call(request, principal, 'GET', '/api/admin/platform-credentials')).status).toBe(403);
        expect(await realtimeHandshake(admin.base, token)).toBe(403);

        test.skip(oidcIssuer === null, 'the userinfo check needs OIDC_ISSUER');
        const userinfo = await request.get(`${oidcIssuer as string}/userinfo`, {
          headers: { Authorization: `Bearer ${token}` },
          failOnStatusCode: false,
        });
        expect(userinfo.status()).toBe(401);
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test('the users API shows the principal and refuses to edit it or its profile', async ({ request, moduleFixture }) => {
      // spec R6, R9, C14, C15, C17
      let install: FixtureInstall | null = null;
      try {
        install = await installWith(request, moduleFixture, 'p402-users', []);
        const shown = await call(request, admin, 'GET', `/api/users/${install.principalId}`);
        expect(shown.status, show(shown)).toBe(200);
        const user = resourceOf(shown);
        expect(user.attributes).toMatchObject({ userType: 'SERVICE', status: 'ACTIVE' });
        expect(user.attributes.email ?? null).toBeNull();
        expect(user.attributes.username ?? null).toBeNull();

        const services = await call(request, admin, 'GET', '/api/users?filter[userType][eq]=SERVICE&page[size]=200');
        expect(services.status, show(services)).toBe(200);
        expect(resourcesOf(services).map((entry) => entry.id)).toContain(install.principalId);

        const profileId = profileIdOf(user);
        const profile = await call(request, admin, 'GET', `/api/profiles/${profileId}`);
        expect(profile.status, show(profile)).toBe(200);
        expect(resourceOf(profile).attributes.servicePrincipal).toBe(true);

        // the principal and its profile are the module host's
        await refusesEdits(request, admin, install.principalId, profileId);
        // the profile cannot be given to anyone else
        if (member !== null) {
          const me = await call(request, member, 'GET', '/api/me');
          expect(me.status, show(me)).toBe(200);
          const memberId = resourceOf(me).id;
          expectError(
            await call(request, admin, 'PATCH', `/api/users/${memberId}`, {
              data: { type: 'users', id: memberId, relationships: { profileId: { data: { type: 'profiles', id: profileId } } } },
            }),
            403,
            'MANAGED_BY_MODULE',
          );
        }
        const after = await call(request, admin, 'GET', `/api/users/${install.principalId}`);
        expect(resourceOf(after).attributes).toMatchObject({ userType: 'SERVICE', status: 'ACTIVE' });
      } finally {
        await uninstallModule(request, admin, install);
      }
      // "by any caller, a platform admin included" (C15). A token reaches its own tenant only, so
      // the platform admin installs the module in its own tenant and is refused there.
      if (platformAdmin !== null) {
        let own: FixtureInstall | null = null;
        try {
          own = await installWith(request, moduleFixture, 'p402-platform-users', [], platformAdmin);
          const shown = await call(request, platformAdmin, 'GET', `/api/users/${own.principalId}`);
          expect(shown.status, show(shown)).toBe(200);
          await refusesEdits(request, platformAdmin, own.principalId, profileIdOf(resourceOf(shown)));
        } finally {
          await uninstallModule(request, platformAdmin, own);
        }
      }
    });

    test("a disabled install's token is refused and stays refused after it is enabled again", async ({
      request,
      moduleFixture,
    }) => {
      // spec R10, R11, C24
      let install: FixtureInstall | null = null;
      try {
        install = await installWith(request, moduleFixture, 'p402-disable', []);
        const first = latestToken(await awaitSignedCalls(install.space));
        expect((await call(request, principalClient(admin.base, first), 'GET', '/api/me')).status).toBe(200);

        await setInstallEnabled(request, admin, install, false);
        // every token the install received so far ends (the disabled notice carries none, C11)
        const before = signedCalls(install.space);
        const tokens = [...new Set(before.map(principalTokenOf).filter((token): token is string => token !== null))];
        for (const token of tokens) {
          const refused = await until(
            () => call(request, principalClient(admin.base, token), 'GET', '/api/me'),
            (result) => result.status === 401,
            15_000,
          );
          expect(refused.status, show(refused)).toBe(401);
        }
        const suspended = await call(request, admin, 'GET', `/api/users/${install.principalId}`);
        expect(resourceOf(suspended).attributes.status).toBe('INACTIVE');

        await setInstallEnabled(request, admin, install, true);
        const after = await awaitSignedCalls(install.space, before.length);
        const fresh = latestToken(after);
        expect(tokens).not.toContain(fresh);
        expect((await call(request, principalClient(admin.base, fresh), 'GET', '/api/me')).status).toBe(200);
        // resume revives no token
        for (const token of tokens) {
          const old = await call(request, principalClient(admin.base, token), 'GET', '/api/me');
          expect(old.status, show(old)).toBe(401);
          expect(errorsOf(old).length).toBeGreaterThan(0);
        }
      } finally {
        await uninstallModule(request, admin, install);
      }
    });
  });

  test('a rotation promotes the pre-published key and keeps the previous one published', async ({ request }) => {
    // spec C3, C5, C6
    const platform = need(platformAdmin, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN');
    const before = await signingKeys(request, platform);
    const next = kidIn(before, 'module-call', 'next');
    const current = kidIn(before, 'module-call', 'current');
    const previous = kidIn(before, 'module-call', 'previous');
    expect(kidsOf((await readJwks(request)).keys), 'the next key is published before it signs').toContain(next);

    const rotation = await rotate(request, platform, 'module-call');
    expect(rotation.attributes).toMatchObject({ purpose: 'module-call', emergency: false, reason: 'acceptance p4/02' });
    expect(rotation.activatedKid).toBe(next);
    expect(rotation.retiredKid).toBe(current);
    expect(rotation.discardedKids).toEqual(previous === null ? [] : [previous]);
    expect([next, current, previous]).not.toContain(rotation.nextKid);
    expect(rotation.location ?? '').toContain(`/api/admin/module-signing-key-rotations/${rotation.id}`);
    expect(typeof rotation.attributes.rotatedAt).toBe('string');

    // every replica reloads on the broadcast: next, current, previous, in that order
    const kids = await jwksKidsUntil(request, (published) => published.join() === [rotation.nextKid, next, current].join());
    expect(kids).toEqual([rotation.nextKid, next, current]);
    const after = await signingKeys(request, platform);
    expect(kidIn(after, 'module-call', 'current')).toBe(next);
    expect(kidIn(after, 'module-call', 'previous')).toBe(current);
    expect(kidIn(after, 'module-call', 'next')).toBe(rotation.nextKid);
    // the other ring did not move
    expect(kidIn(after, 'principal-grant', 'current')).toBe(kidIn(before, 'principal-grant', 'current'));

    // a rotation is a record: listed, kept, never edited or deleted
    const one = await call(request, platform, 'GET', `/api/admin/module-signing-key-rotations/${rotation.id}`);
    expect(one.status, show(one)).toBe(200);
    const listed = await call(request, platform, 'GET', '/api/admin/module-signing-key-rotations');
    expect(resourcesOf(listed).map((entry) => entry.id)).toContain(rotation.id);
    const edit = await update(request, platform, `/api/admin/module-signing-key-rotations/${rotation.id}`, 'module-signing-key-rotations', rotation.id, { reason: 'x' });
    expect([403, 405], show(edit)).toContain(edit.status);
    const removal = await call(request, platform, 'DELETE', `/api/admin/module-signing-key-rotations/${rotation.id}`);
    expect([403, 405], show(removal)).toContain(removal.status);
  });

  test('an emergency rotation replaces every stored key at once', async ({ request }) => {
    // spec C3, C5, C6: a leak of current may have exposed next, so no stored key survives
    const platform = need(platformAdmin, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN');
    const before = await signingKeys(request, platform);
    const old = before.filter((key) => key.purpose === 'module-call').map((key) => key.kid);
    expect(old.length).toBeGreaterThanOrEqual(2);

    const rotation = await rotate(request, platform, 'module-call', true);
    expect(rotation.attributes.emergency).toBe(true);
    expect(rotation.retiredKid).toBeNull();
    expect([...rotation.discardedKids].sort()).toEqual([...old].sort());
    expect(old).not.toContain(rotation.activatedKid);
    expect(old).not.toContain(rotation.nextKid);

    const kids = await jwksKidsUntil(request, (published) => published.join() === [rotation.nextKid, rotation.activatedKid].join());
    expect(kids).toEqual([rotation.nextKid, rotation.activatedKid]);
    const after = await signingKeys(request, platform);
    expect(kidIn(after, 'module-call', 'current')).toBe(rotation.activatedKid);
    expect(kidIn(after, 'module-call', 'next')).toBe(rotation.nextKid);
    expect(kidIn(after, 'module-call', 'previous')).toBeNull();
    for (const kid of old) expect(after.map((key) => key.kid)).not.toContain(kid);
    // the other ring did not move
    expect(kidIn(after, 'principal-grant', 'current')).toBe(kidIn(before, 'principal-grant', 'current'));
  });

  test('calls after a rotation are signed by the promoted key', async ({ request, moduleFixture }) => {
    // spec C3, C4 †
    test.skip(!sliceBuilt('p4/03'), NEEDS_INSTALL);
    const platform = need(platformAdmin, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN');
    let install: FixtureInstall | null = null;
    try {
      install = await installWith(request, moduleFixture, 'p402-rotated', []);
      await awaitSignedCalls(install.space);
      const rotation = await rotate(request, platform, 'module-call');
      await jwksKidsUntil(request, (published) => published[1] === rotation.activatedKid);

      // a replica signs with the promoted key once it has reloaded (C4); each enable sends a notice
      const deadline = Date.now() + 60_000;
      let latestKid: unknown = null;
      while (latestKid !== rotation.activatedKid && Date.now() < deadline) {
        const seenBefore = signedCalls(install.space).length;
        await setInstallEnabled(request, admin, install, false);
        await setInstallEnabled(request, admin, install, true);
        const calls = await awaitSignedCalls(install.space, seenBefore);
        const latest = calls[calls.length - 1];
        const verdict = verifyCall(latest, await contextFor(request, moduleFixture, install, latest));
        expect(verdict.ok, JSON.stringify(verdict)).toBe(true);
        latestKid = verdict.ok ? verdict.header.kid : null;
      }
      expect(latestKid).toBe(rotation.activatedKid);
    } finally {
      await uninstallModule(request, admin, install);
    }
  });
});
