/**
 * P5.08 connected apps and `client_credentials` (kn-dev specs/p5/08-connected-apps.md §6).
 *
 * Kelta Next only. Black-box through the edge: core's records API for the `connected-apps` config
 * type, kn-identity's secret and grant routes and token endpoint on tenant A's issuer, and the API
 * as each token reaches it. One worker runs the file in order (playwright.config.ts). Each case
 * creates its own apps and deletes them.
 */
import { storedId, wire } from '../../support/wire';
import { expect, test } from '@playwright/test';
import {
  api,
  audiences,
  decodeJwt,
  discovery,
  env,
  expectError,
  identity,
  isRecord,
  mintPat,
  needMutation,
  newVerifier,
  relatedId,
  resourceOf,
  resourcesOf,
  show,
  sleep,
  tokenRequest,
  until,
  userinfoStatus,
  authorize,
  codeOf,
  jsonApi,
  reach,
  secret,
  type Resource,
} from '../support/issuer';
import {
  CLIENT_ID,
  REDIRECT_URI,
  SECRET,
  auditEntry,
  clientIdOf,
  codeAppKnown,
  createApp,
  createCodeApp,
  deleteApp,
  dropScratch,
  grantsOf,
  machineToken,
  machineTokenRequest,
  mintSecret,
  patchApp,
  postApp,
  postSecret,
  refusedSoon,
  scratchCollection,
} from '../support/connected-apps';
import { forSlice } from '../support/slices';

/** Runs `body` with a fresh PAT of tenant A's admin, then deletes the PAT. */
async function withAdminPat(request: Parameters<typeof createApp>[0], body: (pat: string) => Promise<void>): Promise<void> {
  const minted = await mintPat(request, env.adminToken);
  expect(minted.status, show(minted)).toBe(201);
  try {
    await body(String(resourceOf(minted).attributes.token));
  } finally {
    await api(request, env.adminToken, 'DELETE', `/api/me/tokens/${resourceOf(minted).id}`);
  }
}

/** A code-flow user token pair of tenant A's admin for `app` (a public app sends `client_id`). */
async function userTokens(
  request: Parameters<typeof createApp>[0],
  playwright: Parameters<typeof authorize>[0],
  created: Resource,
  scope: string,
): Promise<{ access: string; refresh: string }> {
  const verifier = newVerifier();
  const code = codeOf(await authorize(playwright, { clientId: clientIdOf(created), redirectUri: REDIRECT_URI, scope, verifier }));
  const answer = await tokenRequest(request, env.issuer, {
    grant_type: 'authorization_code', code, redirect_uri: REDIRECT_URI, code_verifier: verifier, client_id: clientIdOf(created),
  });
  expect(answer.status, JSON.stringify(answer.json)).toBe(200);
  return { access: String(answer.json.access_token), refresh: String(answer.json.refresh_token) };
}

/** Apps a case made; `afterEach` deletes them. */
const made: Resource[] = [];

async function app(request: Parameters<typeof createApp>[0], attributes: Parameters<typeof createApp>[1] = {}): Promise<Resource> {
  const created = await createApp(request, attributes);
  made.push(created);
  return created;
}

async function codeApp(request: Parameters<typeof createApp>[0], attributes: Parameters<typeof createApp>[1] = {}): Promise<Resource> {
  const created = await createCodeApp(request, attributes);
  made.push(created);
  return created;
}

test.describe('P5.08 connected apps', forSlice('p5/08'), () => {
  test.beforeEach(() => needMutation());

  test.afterEach(async ({ request }) => {
    while (made.length > 0) await deleteApp(request, made.pop() ?? null);
  });

  // -------------------------------------------------------------------------------------------
  // The config type (C1–C3, C13, C14)
  // -------------------------------------------------------------------------------------------

  test('connected-apps is a config type whose clientId and principalId are read-only', async ({ request }) => {
    const result = await api(request, env.adminToken, 'GET', '/api/admin/config/types/connected-apps');
    expect(result.status, show(result)).toBe(200);
    const schema = resourceOf(result).attributes.schema;
    expect(isRecord(schema), show(result)).toBe(true);
    const properties = isRecord((schema as Record<string, unknown>).properties) ? (schema as { properties: Record<string, Record<string, unknown>> }).properties : {};
    expect(properties.clientId?.readOnly, 'clientId is readOnly').toBe(true);
    expect(properties.principalId?.readOnly, 'principalId is readOnly').toBe(true);
    for (const name of ['secret', 'clientSecret', 'clientSecretHash', 'verifier']) {
      expect(properties[name], `${name} is not a property`).toBeUndefined();
    }
  });

  test('creating an app answers a kca_ clientId and never a secret', async ({ request }) => {
    const created = await app(request);
    expect(String(created.attributes.clientId)).toMatch(CLIENT_ID);
    expect(typeof created.attributes.principalId, 'a machine app has a principal').toBe('string');
    const read = await api(request, env.adminToken, 'GET', `/api/connected-apps/${created.id}`);
    expect(read.status, show(read)).toBe(200);
    const text = JSON.stringify(read.body);
    expect(text).not.toMatch(/kcs_/);
    expect(Object.keys(resourceOf(read).attributes)).not.toContain('secret');
  });

  test('a write that names clientId is refused', async ({ request }) => {
    expectError(await postApp(request, { clientId: 'kca_00000000000000000000000000' }), 400, 'systemMaintained', '/data/attributes/clientId');
    const created = await app(request);
    expectError(await patchApp(request, created.id, { clientId: 'kca_00000000000000000000000000' }), 400, 'systemMaintained', '/data/attributes/clientId');
  });

  test('a member without MANAGE_CONNECTED_APPS cannot create an app', async ({ request }) => {
    const member = env.memberToken;
    test.skip(member === null, 'needs MEMBER_TOKEN');
    const result = await postApp(request, {}, member as string);
    expect(result.status, show(result)).toBe(403);
  });

  test('impossible combinations are refused at their pointer', async ({ request }) => {
    expectError(await postApp(request, { clientType: 'public', grantTypes: ['client_credentials'] }), 400, 'PUBLIC_CLIENT_CREDENTIALS');
    expectError(await postApp(request, { grantTypes: ['refresh_token'], scopes: ['api'] }), 400, 'REFRESH_NEEDS_CODE');
    expectError(await postApp(request, { grantTypes: ['authorization_code'], scopes: ['openid'] }), 400, 'REDIRECT_URIS');
    expectError(await postApp(request, { grantTypes: ['client_credentials'], redirectUris: [REDIRECT_URI] }), 400, 'REDIRECT_URIS');
    expectError(await postApp(request, { grantTypes: ['client_credentials'], scopes: ['openid'] }), 400, 'MACHINE_NEEDS_API');
    expectError(await postApp(request, { grantTypes: ['client_credentials'], scopes: ['api', 'email'] }), 400, 'OIDC_SCOPE_NEEDS_CODE');
    expectError(await postApp(request, { scopes: ['api', 'admin'] }), 400, 'enum', '/data/attributes/scopes');
    expectError(await postApp(request, { accessTokenTtlSeconds: 86400 }), 400, 'maxValue', '/data/attributes/accessTokenTtlSeconds');
    expectError(
      await postApp(request, { grantTypes: ['authorization_code'], scopes: ['openid'], redirectUris: ['https://app.example.com/cb#frag'] }),
      400, 'REDIRECT_URIS', '/data/attributes/redirectUris',
    );
    expectError(
      await postApp(request, { grantTypes: ['authorization_code'], scopes: ['openid'], redirectUris: [REDIRECT_URI], permissions: { system: ['VIEW_SETUP'] } }),
      400, 'PERMISSIONS_NEED_MACHINE',
    );
  });

  test('permissions refuse a grant no service principal may hold', async ({ request }) => {
    expectError(await postApp(request, { permissions: { system: ['MANAGE_CONNECTED_APPS'] } }), 400, 'PERMISSION_NOT_GRANTABLE', '/data/attributes/permissions/system');
    expectError(await postApp(request, { permissions: { system: ['MANAGE_USERS'] } }), 400, 'PERMISSION_NOT_GRANTABLE', '/data/attributes/permissions/system');
    expectError(await postApp(request, { permissions: { system: ['API_ACCESS'] } }), 400, 'API_ACCESS_IMPLIED', '/data/attributes/permissions/system');
    expectError(
      await postApp(request, { permissions: { objects: [{ collection: 'users', actions: ['edit'] }] } }),
      400, 'SYSTEM_COLLECTION_WRITE', '/data/attributes/permissions/objects',
    );
    expectError(await postApp(request, { permissions: { objects: [{ collection: 'no_such_collection', actions: ['read'] }] } }), 400, 'COLLECTION_UNKNOWN');
  });

  test("permissions beyond the caller's grants are refused", async ({ request }) => {
    const delegate = env.delegateToken;
    test.skip(delegate === null, 'needs DELEGATE_TOKEN');
    const scratch = await scratchCollection(request);
    try {
      const refused = await postApp(request, { permissions: { objects: [{ collection: scratch.name, actions: ['read'] }] } }, delegate as string);
      expectError(refused, 403, 'CONSENT_EXCEEDS_CALLER', '/data/attributes/permissions/objects/0');
      const plain = await postApp(request, {}, delegate as string);
      expect(plain.status, show(plain)).toBe(201);
      made.push(resourceOf(plain));
    } finally {
      await dropScratch(request, scratch);
    }
  });

  test('writes that widen an app need a signed-in session', async ({ request }) => {
    const machine = await app(request);
    const code = await codeApp(request);
    await withAdminPat(request, async (pat) => {
      expectError(await postApp(request, {}, pat), 403, 'CONNECTED_APP_NEEDS_SESSION');
      expectError(await api(request, pat, 'PATCH', `/api/connected-apps/${code.id}`, {
        data: { type: 'connected-apps', id: code.id, attributes: { redirectUris: [REDIRECT_URI, 'https://elsewhere.example.com/cb'] } },
      }), 403, 'CONNECTED_APP_NEEDS_SESSION');
      expectError(await api(request, pat, 'PATCH', `/api/connected-apps/${machine.id}`, {
        data: { type: 'connected-apps', id: machine.id, attributes: { permissions: { system: ['VIEW_SETUP'] } } },
      }), 403, 'CONNECTED_APP_NEEDS_SESSION');
      const off = await api(request, pat, 'PATCH', `/api/connected-apps/${machine.id}`, {
        data: { type: 'connected-apps', id: machine.id, attributes: { active: false } },
      });
      expect(off.status, `deactivating is a kill switch: ${show(off)}`).toBe(200);
      expectError(await api(request, pat, 'PATCH', `/api/connected-apps/${machine.id}`, {
        data: { type: 'connected-apps', id: machine.id, attributes: { active: true } },
      }), 403, 'CONNECTED_APP_NEEDS_SESSION');
    });
  });

  test('a machine app has a SERVICE principal the users API cannot change', async ({ request }) => {
    const created = await app(request);
    const principalId = wire('usr', String(created.attributes.principalId));
    const user = await api(request, env.adminToken, 'GET', `/api/users/${principalId}`);
    expect(user.status, show(user)).toBe(200);
    expect(resourceOf(user).attributes).toMatchObject({ userType: 'SERVICE', status: 'ACTIVE' });
    const patched = await api(request, env.adminToken, 'PATCH', `/api/users/${principalId}`, {
      data: { type: 'users', id: principalId, attributes: { status: 'INACTIVE' } },
    });
    expectError(patched, 403, 'MANAGED_BY_CONNECTED_APP');
    expectError(await api(request, env.adminToken, 'DELETE', `/api/users/${principalId}`), 403, 'MANAGED_BY_CONNECTED_APP');
  });

  // -------------------------------------------------------------------------------------------
  // Secrets (C5–C7)
  // -------------------------------------------------------------------------------------------

  test('a secret is shown once and never listed', async ({ request }) => {
    const created = await app(request);
    const minted = await postSecret(request, created.id);
    expect(minted.status, show(minted)).toBe(201);
    expect(minted.headers['cache-control'] ?? '').toContain('no-store');
    const resource = resourceOf(minted);
    const value = String(resource.attributes.secret);
    expect(value).toMatch(SECRET);
    expect(resource.attributes.hint).toBe(value.slice(-4));
    expect(Date.parse(String(resource.attributes.expiresAt))).toBeGreaterThan(Date.now());
    const list = await identity(request, env.adminToken, 'GET', `/connected-app-secrets?filter[connectedApp]=${storedId('coa', created.id)}`);
    expect(list.status, show(list)).toBe(200);
    expect(resourcesOf(list).map((r) => r.id)).toContain(resource.id);
    const one = await identity(request, env.adminToken, 'GET', `/connected-app-secrets/${resource.id}`);
    expect(one.status, show(one)).toBe(200);
    for (const answer of [list, one]) {
      expect(JSON.stringify(answer.body)).not.toContain(value);
      expect(JSON.stringify(answer.body)).not.toMatch(/"secret"\s*:/);
    }
  });

  test('a third live secret is refused', async ({ request }) => {
    const created = await app(request);
    await mintSecret(request, created);
    await mintSecret(request, created);
    expectError(await postSecret(request, created.id), 409, 'SECRET_LIMIT_REACHED');
  });

  test('a public app has no secret', async ({ request }) => {
    const created = await codeApp(request, { clientType: 'public' });
    expectError(await postSecret(request, created.id), 409, 'PUBLIC_CLIENT');
  });

  test('a PAT cannot mint a secret', async ({ request }) => {
    const created = await app(request);
    const pat = await mintPat(request, env.adminToken);
    expect(pat.status, show(pat)).toBe(201);
    const token = String(resourceOf(pat).attributes.token);
    try {
      const refused = await postSecret(request, created.id, token);
      expect(refused.status, show(refused)).toBe(403);
    } finally {
      await api(request, env.adminToken, 'DELETE', `/api/me/tokens/${resourceOf(pat).id}`);
    }
  });

  test('a secret for an app with grants the caller lacks is refused', async ({ request }) => {
    const delegate = env.delegateToken;
    test.skip(delegate === null, 'needs DELEGATE_TOKEN');
    const scratch = await scratchCollection(request);
    try {
      const created = await app(request, { permissions: { objects: [{ collection: scratch.name, actions: ['read'] }] } });
      expectError(await postSecret(request, created.id, delegate as string), 403, 'CONSENT_EXCEEDS_CALLER');
      const plain = await app(request);
      const allowed = await postSecret(request, plain.id, delegate as string);
      expect(allowed.status, show(allowed)).toBe(201);
      secret(String(resourceOf(allowed).attributes.secret));
    } finally {
      await dropScratch(request, scratch);
    }
  });

  test('a deleted secret is refused at once and the other still works', async ({ request }) => {
    const created = await app(request);
    const first = await mintSecret(request, created);
    const second = await mintSecret(request, created);
    await machineToken(request, created, first.value);
    const deleted = await identity(request, env.adminToken, 'DELETE', `/connected-app-secrets/${first.id}`);
    expect(deleted.status, show(deleted)).toBe(204);
    const refused = await machineTokenRequest(request, clientIdOf(created), first.value);
    expect(refused.status).toBe(401);
    expect(refused.json.error).toBe('invalid_client');
    expect((await machineTokenRequest(request, clientIdOf(created), second.value)).status).toBe(200);
  });

  // -------------------------------------------------------------------------------------------
  // client_credentials (C11–C15)
  // -------------------------------------------------------------------------------------------

  test('discovery advertises client_credentials', async ({ request }) => {
    const document = await discovery(request, env.issuer);
    expect(document.grant_types_supported ?? []).toContain('client_credentials');
  });

  test('client_credentials issues a principal token with client_secret_basic', async ({ request }) => {
    const created = await app(request, { accessTokenTtlSeconds: 600 });
    const { value } = await mintSecret(request, created);
    const answer = await machineTokenRequest(request, clientIdOf(created), value);
    expect(answer.status, JSON.stringify(answer.json)).toBe(200);
    expect(answer.headers['cache-control'] ?? '').toContain('no-store');
    expect(answer.json).toMatchObject({ token_type: 'Bearer', expires_in: 600, scope: 'api' });
    expect(answer.json.refresh_token).toBeUndefined();
    expect(answer.json.id_token).toBeUndefined();
    const { header, claims } = decodeJwt(String(answer.json.access_token));
    expect(String(header.typ).toLowerCase()).toMatch(/^(application\/)?at\+jwt$/);
    expect(claims).toMatchObject({
      iss: env.issuer,
      sub: created.attributes.principalId,
      client_id: clientIdOf(created),
      user_type: 'SERVICE',
      auth_method: 'service',
    });
    expect(audiences(claims)).toEqual([`${env.issuer}/api`]);
    expect(claims.email).toBeUndefined();
    expect(Number(claims.exp) - Number(claims.iat)).toBe(600);
    const me = await api(request, String(answer.json.access_token), 'GET', '/api/me');
    expect(me.status, show(me)).toBe(200);
    expect(resourceOf(me).id).toBe(wire('usr', String(created.attributes.principalId)));
  });

  test('client_secret_post works too', async ({ request }) => {
    const created = await app(request);
    const { value } = await mintSecret(request, created);
    const answer = await tokenRequest(request, env.issuer, {
      grant_type: 'client_credentials',
      client_id: clientIdOf(created),
      client_secret: value,
    });
    expect(answer.status, JSON.stringify(answer.json)).toBe(200);
  });

  test('a wrong secret or an unknown client is invalid_client', async ({ request }) => {
    const created = await app(request);
    await machineToken(request, created, (await mintSecret(request, created)).value);
    const wrong = await machineTokenRequest(request, clientIdOf(created), `kcs_${'A'.repeat(43)}`);
    expect(wrong.status).toBe(401);
    expect(wrong.json.error).toBe('invalid_client');
    expect(wrong.headers['www-authenticate'] ?? '').toMatch(/^Basic/i);
    const unknown = await machineTokenRequest(request, 'kca_00000000000000000000000000', `kcs_${'A'.repeat(43)}`);
    expect(unknown.status).toBe(401);
    expect(unknown.json.error).toBe('invalid_client');
  });

  test("a scope outside the app's machine scopes is invalid_scope", async ({ request }) => {
    const created = await app(request);
    const { value } = await mintSecret(request, created);
    await machineToken(request, created, value);
    for (const scope of ['openid', 'api email', 'admin']) {
      const answer = await machineTokenRequest(request, clientIdOf(created), value, scope);
      expect(answer.status, scope).toBe(400);
      expect(answer.json.error, scope).toBe('invalid_scope');
    }
    expect((await machineTokenRequest(request, clientIdOf(created), value, 'api')).status).toBe(200);
  });

  test('an app without client_credentials is unauthorized_client', async ({ request }) => {
    const created = await codeApp(request);
    const { value } = await mintSecret(request, created);
    const answer = await machineTokenRequest(request, clientIdOf(created), value);
    expect(answer.status).toBe(400);
    expect(answer.json.error).toBe('unauthorized_client');
  });

  test("an app is unknown at another tenant's issuer", async ({ request }) => {
    const other = env.tenantBIssuer;
    test.skip(other === null, 'needs TENANT_B_ISSUER');
    const created = await app(request);
    const { value } = await mintSecret(request, created);
    await machineToken(request, created, value);
    const answer = await machineTokenRequest(request, clientIdOf(created), value, undefined, other as string);
    expect(answer.status).toBe(401);
    expect(answer.json.error).toBe('invalid_client');
  });

  test("a machine token acts with exactly the app's grants", async ({ request }) => {
    const granted = await scratchCollection(request, { canRead: true, canCreate: true });
    const other = await scratchCollection(request);
    try {
      const created = await app(request, { permissions: { objects: [{ collection: granted.name, actions: ['read', 'create'] }] } });
      const { value } = await mintSecret(request, created);
      const token = await machineToken(request, created, value);
      const written = await api(request, token, 'POST', `/api/${granted.name}`, {
        data: { type: granted.name, attributes: { label: 'by the app' } },
      });
      expect(written.status, show(written)).toBe(201);
      expect(relatedId(resourceOf(written), 'createdBy') ?? resourceOf(written).attributes.createdBy).toBe(wire('usr', String(created.attributes.principalId)));
      expect((await api(request, token, 'GET', `/api/${granted.name}`)).status).toBe(200);
      expect((await api(request, token, 'GET', `/api/${other.name}`)).status).toBe(403);
      expect((await api(request, token, 'POST', `/api/${other.name}`, { data: { type: other.name, attributes: { label: 'x' } } })).status).toBe(403);
    } finally {
      await dropScratch(request, granted);
      await dropScratch(request, other);
    }
  });

  test('a grant change applies to a live token', async ({ request }) => {
    const scratch = await scratchCollection(request);
    try {
      const created = await app(request, { permissions: { objects: [{ collection: scratch.name, actions: ['read'] }] } });
      const { value } = await mintSecret(request, created);
      const token = await machineToken(request, created, value);
      expect((await api(request, token, 'GET', `/api/${scratch.name}`)).status).toBe(200);
      const changed = await patchApp(request, created.id, { permissions: {} });
      expect(changed.status, show(changed)).toBe(200);
      const last = await until(() => api(request, token, 'GET', `/api/${scratch.name}`), (r) => r.status === 403);
      expect(last.status, show(last)).toBe(403);
    } finally {
      await dropScratch(request, scratch);
    }
  });

  test('a machine token cannot mint a PAT or read userinfo', async ({ request }) => {
    const created = await app(request);
    const { value } = await mintSecret(request, created);
    const token = await machineToken(request, created, value);
    expect((await mintPat(request, token)).status).toBe(403);
    expect(await userinfoStatus(request, env.issuer, token)).toBe(401);
  });

  test('deactivating an app ends its tokens and reactivating revives none', async ({ request }) => {
    const created = await app(request);
    const { value } = await mintSecret(request, created);
    const token = await machineToken(request, created, value);
    expect((await api(request, token, 'GET', '/api/me')).status).toBe(200);
    expect((await patchApp(request, created.id, { active: false })).status).toBe(200);
    expect(await refusedSoon(request, token)).toBe(401);
    const refused = await until(() => machineTokenRequest(request, clientIdOf(created), value), (a) => a.status === 401);
    expect(refused.json.error).toBe('invalid_client');
    expect((await patchApp(request, created.id, { active: true })).status).toBe(200);
    const fresh = await until(() => machineTokenRequest(request, clientIdOf(created), value), (a) => a.status === 200);
    expect(fresh.status, JSON.stringify(fresh.json)).toBe(200);
    expect((await api(request, token, 'GET', '/api/me')).status, 'the old token stays refused').toBe(401);
    expect((await api(request, String(fresh.json.access_token), 'GET', '/api/me')).status).toBe(200);
  });

  // -------------------------------------------------------------------------------------------
  // Grants (C19–C21)
  // -------------------------------------------------------------------------------------------

  test('each machine token is a grant the admin lists, newest first', async ({ request }) => {
    const created = await app(request);
    const { value } = await mintSecret(request, created);
    const first = decodeJwt(await machineToken(request, created, value)).claims;
    await sleep(1_100);
    const second = decodeJwt(await machineToken(request, created, value)).claims;
    const grants = await grantsOf(request, created);
    expect(grants.length).toBe(2);
    const [newest, older] = grants;
    expect(Date.parse(String(newest.attributes.createdAt))).toBeGreaterThan(Date.parse(String(older.attributes.createdAt)));
    expect(Date.parse(String(newest.attributes.expiresAt))).toBe(Number(second.exp) * 1000);
    expect(Date.parse(String(older.attributes.expiresAt))).toBe(Number(first.exp) * 1000);
    for (const grant of grants) {
      expect(grant.type).toBe('connected-app-grants');
      expect(grant.attributes).toMatchObject({ grantType: 'client_credentials', scope: ['api'], revokedAt: null });
      expect(relatedId(grant, 'user')).toBe(created.attributes.principalId);
      expect(JSON.stringify(grant)).not.toContain(String(first.jti));
      expect(JSON.stringify(grant)).not.toContain(String(second.jti));
    }
  });

  test('revoking one grant ends its token only', async ({ request }) => {
    const created = await app(request);
    const { value } = await mintSecret(request, created);
    const first = await machineToken(request, created, value);
    await sleep(1_100);
    const second = await machineToken(request, created, value);
    const listed = await grantsOf(request, created);
    expect(listed.length).toBe(2);
    const grant = listed[1];
    expect(Date.parse(String(grant.attributes.expiresAt)), 'the older grant is the first token').toBe(Number(decodeJwt(first).claims.exp) * 1000);
    const revoked = await identity(request, env.adminToken, 'DELETE', `/connected-app-grants/${grant.id}`);
    expect(revoked.status, show(revoked)).toBe(204);
    expect(await refusedSoon(request, first)).toBe(401);
    expect((await api(request, second, 'GET', '/api/me')).status).toBe(200);
    const again = await identity(request, env.adminToken, 'DELETE', `/connected-app-grants/${grant.id}`);
    expect(again.status, 'revoking again is 204 too').toBe(204);
    const active = await grantsOf(request, created, true);
    expect(active.map((g) => g.id)).not.toContain(grant.id);
    const shown = await identity(request, env.adminToken, 'GET', `/connected-app-grants/${grant.id}`);
    expect(resourceOf(shown).attributes.revokeReason).toBe('admin-revoke');
  });

  test("another tenant cannot reach an app's secrets or grants", async ({ request }) => {
    const otherIssuer = env.tenantBIssuer;
    const otherToken = env.tenantBToken;
    test.skip(otherIssuer === null || otherToken === null, 'needs TENANT_B_ISSUER and TENANT_B_TOKEN');
    const created = await app(request);
    const { id: secretId, value } = await mintSecret(request, created);
    await machineToken(request, created, value);
    const [grant] = await grantsOf(request, created);
    const at = (path: string) => reach(`${otherIssuer as string}${path}`, otherIssuer as string);
    const body = {
      data: { type: 'connected-app-secrets', attributes: {}, relationships: { connectedApp: { data: { type: 'connected-apps', id: storedId('coa', created.id) } } } },
    };
    expect((await jsonApi(request, at('/connected-app-secrets'), otherToken, 'POST', body)).status).toBe(404);
    expect((await jsonApi(request, at(`/connected-app-secrets/${secretId}`), otherToken, 'GET')).status).toBe(404);
    expect((await jsonApi(request, at(`/connected-app-secrets/${secretId}`), otherToken, 'DELETE')).status).toBe(404);
    expect((await jsonApi(request, at(`/connected-app-grants?filter[connectedApp]=${storedId('coa', created.id)}`), otherToken, 'GET')).status).toBe(404);
    expect((await jsonApi(request, at(`/connected-app-grants/${grant.id}`), otherToken, 'GET')).status).toBe(404);
    expect((await jsonApi(request, at(`/connected-app-grants/${grant.id}`), otherToken, 'DELETE')).status).toBe(404);
    expect((await grantsOf(request, created, true)).map((g) => g.id), 'the grant is still live').toContain(grant.id);
  });

  test('deleting an app ends its tokens and retires its principal', async ({ request }) => {
    const created = await createApp(request);
    const { value } = await mintSecret(request, created);
    const token = await machineToken(request, created, value);
    const deleted = await api(request, env.adminToken, 'DELETE', `/api/connected-apps/${created.id}`);
    expect(deleted.status, show(deleted)).toBe(204);
    expect(await refusedSoon(request, token)).toBe(401);
    const refused = await until(() => machineTokenRequest(request, clientIdOf(created), value), (a) => a.status === 401);
    expect(refused.json.error).toBe('invalid_client');
    const principal = await api(request, env.adminToken, 'GET', `/api/users/${wire('usr', String(created.attributes.principalId))}`);
    expect(principal.status, show(principal)).toBe(200);
    expect(resourceOf(principal).attributes.status).toBe('INACTIVE');
  });

  // -------------------------------------------------------------------------------------------
  // The code flow and user tokens (C9, C15–C18)
  // -------------------------------------------------------------------------------------------

  test('the code flow issues an app token for the user with auth_method app', async ({ request, playwright }) => {
    const created = await codeApp(request);
    const { value } = await mintSecret(request, created);
    const verifier = newVerifier();
    const outcome = await authorize(playwright, { clientId: clientIdOf(created), redirectUri: REDIRECT_URI, scope: 'openid profile api', verifier });
    const code = codeOf(outcome);
    const answer = await tokenRequest(request, env.issuer, {
      grant_type: 'authorization_code', code, redirect_uri: REDIRECT_URI, code_verifier: verifier,
    }, { clientId: clientIdOf(created), secret: value });
    expect(answer.status, JSON.stringify(answer.json)).toBe(200);
    expect(typeof answer.json.refresh_token).toBe('string');
    expect(typeof answer.json.id_token).toBe('string');
    const { claims } = decodeJwt(String(answer.json.access_token));
    expect(claims).toMatchObject({ client_id: clientIdOf(created), auth_method: 'app', user_type: 'INTERNAL' });
    expect(audiences(claims)).toEqual([`${env.issuer}/api`]);
    expect((await api(request, String(answer.json.access_token), 'GET', '/api/me')).status).toBe(200);
    const grants = await grantsOf(request, created);
    expect(grants.map((g) => g.attributes.grantType)).toContain('authorization_code');
  });

  test('the code flow needs PKCE and a registered redirect URI', async ({ request, playwright }) => {
    const created = await codeApp(request);
    const noPkce = await authorize(playwright, { clientId: clientIdOf(created), redirectUri: REDIRECT_URI, scope: 'openid', verifier: null });
    expect(noPkce.callback, 'the error goes back to the app').not.toBeNull();
    expect((noPkce.callback as URL).searchParams.get('error')).toBe('invalid_request');
    expect((noPkce.callback as URL).searchParams.get('code')).toBeNull();
    const wrongUri = 'http://127.0.0.1:53682/p508/other';
    const unregistered = await authorize(playwright, { clientId: clientIdOf(created), redirectUri: wrongUri, scope: 'openid', verifier: newVerifier() });
    expect(unregistered.callback, 'never redirected to an unregistered URI').toBeNull();
    expect(unregistered.lastStatus).toBe(400);
    const wideScope = await authorize(playwright, { clientId: clientIdOf(created), redirectUri: REDIRECT_URI, scope: 'openid email', verifier: newVerifier() });
    expect((wideScope.callback as URL | null)?.searchParams.get('error')).toBe('invalid_scope');
  });

  test('without the api scope a user token cannot reach the API', async ({ request, playwright }) => {
    const created = await codeApp(request, { scopes: ['openid', 'profile'], grantTypes: ['authorization_code'] });
    const { value } = await mintSecret(request, created);
    const verifier = newVerifier();
    const code = codeOf(await authorize(playwright, { clientId: clientIdOf(created), redirectUri: REDIRECT_URI, scope: 'openid profile', verifier }));
    const answer = await tokenRequest(request, env.issuer, {
      grant_type: 'authorization_code', code, redirect_uri: REDIRECT_URI, code_verifier: verifier,
    }, { clientId: clientIdOf(created), secret: value });
    expect(answer.status, JSON.stringify(answer.json)).toBe(200);
    const token = String(answer.json.access_token);
    expect(audiences(decodeJwt(token).claims)).toEqual([`${env.issuer}/userinfo`]);
    expect((await api(request, token, 'GET', '/api/me')).status).toBe(401);
    expect(await userinfoStatus(request, env.issuer, token)).toBe(200);
  });

  test("an app's user token cannot mint a PAT", async ({ request, playwright }) => {
    const created = await codeApp(request);
    const { value } = await mintSecret(request, created);
    const verifier = newVerifier();
    const code = codeOf(await authorize(playwright, { clientId: clientIdOf(created), redirectUri: REDIRECT_URI, scope: 'openid api', verifier }));
    const answer = await tokenRequest(request, env.issuer, {
      grant_type: 'authorization_code', code, redirect_uri: REDIRECT_URI, code_verifier: verifier,
    }, { clientId: clientIdOf(created), secret: value });
    expect(answer.status, JSON.stringify(answer.json)).toBe(200);
    const token = String(answer.json.access_token);
    expect((await mintPat(request, token)).status).toBe(403);
    expect((await postSecret(request, created.id, token)).status).toBe(403);
  });

  test("deactivating a code-flow app ends its users' tokens and refresh families", async ({ request, playwright }) => {
    const created = await codeApp(request, { clientType: 'public' });
    const tokens = await userTokens(request, playwright, created, 'openid api');
    expect((await api(request, tokens.access, 'GET', '/api/me')).status).toBe(200);
    expect((await patchApp(request, created.id, { active: false })).status).toBe(200);
    expect(await refusedSoon(request, tokens.access)).toBe(401);
    expect((await patchApp(request, created.id, { active: true })).status).toBe(200);
    await codeAppKnown(request, created);
    const refreshed = await tokenRequest(request, env.issuer, { grant_type: 'refresh_token', refresh_token: tokens.refresh, client_id: clientIdOf(created) });
    expect(refreshed.status, JSON.stringify(refreshed.json)).toBe(400);
    expect(refreshed.json.error, 'the family was revoked, not only refused while inactive').toBe('invalid_grant');
  });

  test("narrowing an app's scopes ends its wider user tokens", async ({ request, playwright }) => {
    const created = await codeApp(request, { clientType: 'public' });
    const tokens = await userTokens(request, playwright, created, 'openid api');
    expect((await api(request, tokens.access, 'GET', '/api/me')).status).toBe(200);
    expect((await patchApp(request, created.id, { scopes: ['openid', 'profile'] })).status).toBe(200);
    expect(await refusedSoon(request, tokens.access)).toBe(401);
    const refreshed = await until(
      () => tokenRequest(request, env.issuer, { grant_type: 'refresh_token', refresh_token: tokens.refresh, client_id: clientIdOf(created) }),
      (a) => a.status === 400,
      15_000,
    );
    expect(refreshed.json.error).toBe('invalid_grant');
  });

  test('a public app refreshes with client_id only', async ({ request, playwright }) => {
    const created = await codeApp(request, { clientType: 'public' });
    const verifier = newVerifier();
    const code = codeOf(await authorize(playwright, { clientId: clientIdOf(created), redirectUri: REDIRECT_URI, scope: 'openid api', verifier }));
    const redeemed = await tokenRequest(request, env.issuer, {
      grant_type: 'authorization_code', code, redirect_uri: REDIRECT_URI, code_verifier: verifier, client_id: clientIdOf(created),
    });
    expect(redeemed.status, JSON.stringify(redeemed.json)).toBe(200);
    const refreshed = await tokenRequest(request, env.issuer, {
      grant_type: 'refresh_token', refresh_token: String(redeemed.json.refresh_token), client_id: clientIdOf(created),
    });
    expect(refreshed.status, JSON.stringify(refreshed.json)).toBe(200);
    expect(refreshed.json.refresh_token).not.toBe(redeemed.json.refresh_token);
    const machine = await tokenRequest(request, env.issuer, { grant_type: 'client_credentials', client_id: clientIdOf(created) });
    expect(machine.status).toBe(401);
    expect(machine.json.error).toBe('invalid_client');
  });

  // -------------------------------------------------------------------------------------------
  // Audit (C22)
  // -------------------------------------------------------------------------------------------

  test('issues, refusals and secrets are audited without a secret', async ({ request }) => {
    const created = await app(request);
    const { value } = await mintSecret(request, created);
    await machineToken(request, created, value);
    await machineTokenRequest(request, clientIdOf(created), `kcs_${'B'.repeat(43)}`);
    for (const eventType of ['connected-app.secret-created', 'connected-app.token-issued', 'connected-app.token-refused']) {
      const entry = await auditEntry(request, eventType, created.id);
      expect(entry, `${eventType} for the app`).not.toBeNull();
      const text = JSON.stringify(entry);
      expect(text, eventType).not.toContain(value);
      expect(text, eventType).not.toMatch(/kcs_[A-Za-z0-9_-]{43}/);
    }
  });
});
