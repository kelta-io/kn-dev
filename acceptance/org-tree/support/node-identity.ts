/**
 * P9.09 — customer-brought identity: shared helpers for ../tests/email-domains.spec.ts and
 * node-identity.spec.ts (spec: kn-dev/specs/p9/09-customer-identity.md). Not a test file.
 *
 * Kelta Next only. Every case is `forSlice('p9/09')`.
 *
 * Environment, beyond ./org-tree.ts's, ./sign-in.ts's and ./domains.ts's (DNS_STAND_IN_URL):
 *   KEYCLOAK_URL             where the suite reaches Keycloak (default https://localhost:8443)
 *   KEYCLOAK_ISSUER_ORIGIN   the origin Keycloak issues (default https://keycloak:8443)
 *   KEYCLOAK_ADMIN, KEYCLOAK_ADMIN_PASSWORD
 *                            Keycloak's master-realm admin (local-only literals). The federation
 *                            cases skip without them, as acceptance/auth's do.
 *
 * Email domains are `<tag>-<run>.mail.example.test`: unique per run, under a reserved TLD
 * (RFC 2606), proven through the DNS stand-in and never mailed. Every case deletes what it added.
 * This file holds its own small Keycloak client: the suite never imports another suite's runtime.
 */
import { randomBytes } from 'node:crypto';

import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';

import { admin, adminSetting, call, expectStatus, isRecord, resourceOf, resourcesOf, RUN, type ApiResult, type Client, type Resource } from './org-tree';
import { checkUntil as checkHostUntil, dnsStandIn, publishTxt, proofOf } from './domains';
import { Browser, claim, claimId, decodeEntities, formWith, issuer, issuerCall, profileIdOf, type Form, type Page, type Person } from './sign-in';
import { registerSecret } from './run-secrets';

export const EMAIL_DOMAINS = 'org-node-email-domains';
export const EMAIL_CHECKS = 'org-node-email-domain-checks';
export const ALLOWED_METHODS = 'identity.sign-in.allowed-methods';
export const NODE_MFA = 'identity.mfa.required';
export const MIN_LENGTH = 'identity.password.min-length';

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

const trim = (value: string): string => value.replace(/\/+$/, '');

/** The email-domain adds one run of both files makes, with room to spare (spec R8). */
export const EMAIL_DOMAIN_HEADROOM = 40;

/**
 * Tenant A must allow the run's email domains (spec R8, §5 Q5): FREE allows none, and the tier
 * above 20 adds a day, fewer than one run makes. Fail once, up front, with the reason.
 */
export async function checkEmailDomainHeadroom(request: APIRequestContext): Promise<void> {
  for (const key of ['quota.max-email-domains', 'quota.email-domain-adds-per-day']) {
    const setting = await adminSetting(request, admin, key);
    const limit = setting.resource.attributes.value;
    const used = (setting.meta.usage as { used?: number } | undefined)?.used ?? 0;
    if (typeof limit === 'number' && limit - used < EMAIL_DOMAIN_HEADROOM) {
      throw new Error(
        `tenant A has room for ${limit - used} more under ${key} (${limit}, ${used} used); the suite needs ${EMAIL_DOMAIN_HEADROOM}: ` +
          'raise its tenant value (null is unlimited) for the run',
      );
    }
  }
}

/** A mail domain unique to this run and case. */
export function testDomain(tag: string): string {
  return `${tag}-${RUN}.mail.example.test`;
}

export function unique(prefix: string): string {
  return `${prefix}-${RUN}-${randomBytes(3).toString('hex')}`;
}

// ---------------------------------------------------------------------------------------------
// Email domains (spec R1–R8, R23).
// ---------------------------------------------------------------------------------------------

export function emailDomainDocument(domain: string, nodeId: string | null, signInMethod?: string): unknown {
  const relationships = nodeId === null ? {} : { orgNode: { data: { type: 'org-nodes', id: nodeId } } };
  const attributes: Record<string, unknown> = signInMethod === undefined ? { domain } : { domain, signInMethod };
  return { data: { type: EMAIL_DOMAINS, attributes, relationships } };
}

export function postEmailDomain(
  request: APIRequestContext,
  client: Client,
  domain: string,
  nodeId: string | null,
  signInMethod?: string,
): Promise<ApiResult> {
  return call(request, client, 'POST', `/api/${EMAIL_DOMAINS}`, emailDomainDocument(domain, nodeId, signInMethod));
}

/** Adds an email domain; asserts 201 and pushes its id onto `owned` before anything else can fail. */
export async function addEmailDomain(
  request: APIRequestContext,
  domain: string,
  nodeId: string,
  owned: string[],
  signInMethod?: string,
  client: Client = admin,
): Promise<Resource> {
  const result = await postEmailDomain(request, client, domain, nodeId, signInMethod);
  expect(result.status, `add ${domain}: ${JSON.stringify(result.body)}`).toBe(201);
  const row = resourceOf(result);
  owned.push(row.id);
  return row;
}

export function getEmailDomain(request: APIRequestContext, client: Client, id: string): Promise<ApiResult> {
  return call(request, client, 'GET', `/api/${EMAIL_DOMAINS}/${encodeURIComponent(id)}`);
}

export async function emailDomainRow(request: APIRequestContext, id: string, client: Client = admin): Promise<Resource> {
  const result = await getEmailDomain(request, client, id);
  expectStatus(result, 200);
  return resourceOf(result);
}

export function patchEmailDomain(
  request: APIRequestContext,
  id: string,
  attributes: Record<string, unknown>,
  relationships: Record<string, unknown> = {},
): Promise<ApiResult> {
  return call(request, admin, 'PATCH', `/api/${EMAIL_DOMAINS}/${encodeURIComponent(id)}`, {
    data: { type: EMAIL_DOMAINS, id, attributes, relationships },
  });
}

export function deleteEmailDomain(request: APIRequestContext, id: string, client: Client = admin): Promise<ApiResult> {
  return call(request, client, 'DELETE', `/api/${EMAIL_DOMAINS}/${encodeURIComponent(id)}`);
}

/** Deletes each email domain (204, or 404 when a case already did). */
export async function dropEmailDomains(request: APIRequestContext, ids: readonly string[], client: Client = admin): Promise<void> {
  for (const id of ids) {
    const result = await deleteEmailDomain(request, id, client);
    expect([204, 404], `clean up email domain ${id}: ${JSON.stringify(result.body)}`).toContain(result.status);
  }
}

export function postEmailCheck(request: APIRequestContext, client: Client, domainId: string): Promise<ApiResult> {
  return call(request, client, 'POST', `/api/${EMAIL_CHECKS}`, {
    data: { type: EMAIL_CHECKS, relationships: { domain: { data: { type: EMAIL_DOMAINS, id: domainId } } } },
  });
}

export async function emailChecksOf(request: APIRequestContext, domainId: string, client: Client = admin): Promise<Resource[]> {
  const result = await call(request, client, 'GET', `/api/${EMAIL_CHECKS}?filter[domain][eq]=${encodeURIComponent(domainId)}`);
  expectStatus(result, 200);
  return resourcesOf(result);
}

const CHECK_SPACING_MS = Number(optional('CHECK_SPACING_MS') ?? '11000');

/** Runs email-domain checks until one answers `result`, spacing them past the throttle (spec R9). */
export async function checkEmailUntil(
  request: APIRequestContext,
  domainId: string,
  result: string,
  client: Client = admin,
  tries = 6,
): Promise<Resource> {
  let last: ApiResult | null = null;
  let throttled = 0;
  for (let attempt = 0; attempt < tries; attempt++) {
    last = await postEmailCheck(request, client, domainId);
    if (last.status === 201 && resourceOf(last).attributes.result === result) {
      return resourceOf(last);
    }
    if (last.status === 429 && throttled++ < tries) {
      attempt--;
    }
    await new Promise((resolve) => setTimeout(resolve, CHECK_SPACING_MS));
  }
  throw new Error(`no ${result} check for email domain ${domainId}: last ${JSON.stringify(last?.body)}`);
}

/**
 * Adds `domain` at `nodeId`, publishes its proof and checks until it is ACTIVE. Its id goes in
 * `owned`, its proof name in `proofs`.
 */
export async function verifyEmailDomain(
  request: APIRequestContext,
  domain: string,
  nodeId: string,
  owned: string[],
  proofs: string[],
  signInMethod?: string,
  client: Client = admin,
): Promise<Resource> {
  const row = await addEmailDomain(request, domain, nodeId, owned, signInMethod, client);
  const proof = proofOf(row);
  proofs.push(proof.recordName);
  await publishTxt(proof.recordName, proof.recordValue);
  await checkEmailUntil(request, row.id, 'VERIFIED', client);
  const now = await emailDomainRow(request, row.id, client);
  expect(now.attributes.status, 'VERIFIED makes the email domain ACTIVE').toBe('ACTIVE');
  return now;
}

export { checkHostUntil, dnsStandIn };

/** The name of the tenant's `password` method (p5/02 seeds one). */
export async function passwordMethodName(request: APIRequestContext): Promise<string> {
  const result = await call(request, admin, 'GET', '/api/auth-methods?filter[kind][eq]=password');
  expectStatus(result, 200);
  const rows = resourcesOf(result);
  expect(rows.length, 'the tenant has a password method').toBeGreaterThan(0);
  return String(rows[0].attributes.name);
}

// ---------------------------------------------------------------------------------------------
// People at an email domain.
// ---------------------------------------------------------------------------------------------

/** An address at `domain`, unique per call. */
export function emailAt(domain: string): string {
  return `acc-p909-${randomBytes(4).toString('hex')}@${domain}`;
}

/**
 * A tenant A user with `email`, a password set through a claim link, and a root assignment only
 * when `rootProfile` is given (02 R3).
 */
export async function personWithEmail(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  email: string,
  rootProfile: string | null,
): Promise<Person> {
  const relationships = rootProfile === null ? {} : { profileId: { data: { type: 'profiles', id: await profileIdOf(request, rootProfile) } } };
  const created = await call(request, admin, 'POST', '/api/users', {
    data: { type: 'users', attributes: { email, firstName: 'Acceptance', lastName: 'Customer', userType: 'INTERNAL' }, relationships },
  });
  expect(created.status, JSON.stringify(created.body)).toBe(201);
  const id = resourceOf(created).id;
  return { id, email, password: await claim(playwright, request, id) };
}

/** `POST I/auth/password/change` with `token` (p1/09b): its status and first error code. */
export function changePassword(
  request: APIRequestContext,
  token: string,
  currentPassword: string,
  newPassword: string,
): Promise<{ status: number; code: string | null }> {
  return issuerCall(request, 'POST', '/auth/password/change', token, {
    data: { type: 'password-changes', attributes: { currentPassword, newPassword } },
  });
}

/** The issuer's origin, or null when OIDC_ISSUER is unset. */
export function issuerOrigin(): string | null {
  return issuer === null ? null : new URL(issuer).origin;
}

// ---------------------------------------------------------------------------------------------
// Node values of the sign-in policy (spec R24), through 08's setting values.
// ---------------------------------------------------------------------------------------------

export function nodePolicyDocument(key: string, nodeId: string | null, value: unknown, scope = 'org-node'): unknown {
  const relationships = nodeId === null ? {} : { orgNodeId: { data: { type: 'org-nodes', id: nodeId } } };
  return { data: { type: 'setting-values', attributes: { key, scope, value }, relationships } };
}

export function postNodePolicy(request: APIRequestContext, key: string, nodeId: string | null, value: unknown, scope = 'org-node'): Promise<ApiResult> {
  return call(request, admin, 'POST', '/api/admin/setting-values', nodePolicyDocument(key, nodeId, value, scope));
}

/** Sets a node value; returns its id for clean-up. */
export async function setNodePolicy(request: APIRequestContext, key: string, nodeId: string, value: unknown, owned: string[]): Promise<void> {
  const result = await postNodePolicy(request, key, nodeId, value);
  expect(result.status, `set ${key} at ${nodeId}: ${JSON.stringify(result.body)}`).toBe(201);
  owned.push(resourceOf(result).id);
}

export async function dropNodePolicies(request: APIRequestContext, ids: readonly string[]): Promise<void> {
  for (const id of ids) {
    const result = await call(request, admin, 'DELETE', `/api/admin/setting-values/${encodeURIComponent(id)}`);
    expect([204, 404], `clean up setting value ${id}: ${JSON.stringify(result.body)}`).toContain(result.status);
  }
}

// ---------------------------------------------------------------------------------------------
// Rows through the record API, removed in reverse order.
// ---------------------------------------------------------------------------------------------

export class Undo {
  private readonly steps: Array<() => Promise<void>> = [];

  add(step: () => Promise<void>): void {
    this.steps.push(step);
  }

  async run(): Promise<void> {
    while (this.steps.length > 0) {
      const step = this.steps.pop() as () => Promise<void>;
      await step();
    }
  }
}

export async function createRow(
  request: APIRequestContext,
  collection: string,
  attributes: Record<string, unknown>,
  relationships: Record<string, unknown> = {},
): Promise<string> {
  const result = await call(request, admin, 'POST', `/api/${collection}`, { data: { type: collection, attributes, relationships } });
  expect(result.status, `create ${collection}: ${JSON.stringify(result.body)}`).toBe(201);
  return resourceOf(result).id;
}

export async function dropRow(request: APIRequestContext, collection: string, id: string): Promise<void> {
  const result = await call(request, admin, 'DELETE', `/api/${collection}/${encodeURIComponent(id)}`);
  expect([204, 404], `clean up ${collection} ${id}: ${JSON.stringify(result.body)}`).toContain(result.status);
}

export function nodeRelationship(nodeId: string): Record<string, unknown> {
  return { orgNodeId: { data: { type: 'org-nodes', id: nodeId } } };
}

// ---------------------------------------------------------------------------------------------
// Keycloak (the external IdP of the Phase 5 test overlays).
// ---------------------------------------------------------------------------------------------

export const keycloak = {
  get url(): string {
    return trim(optional('KEYCLOAK_URL') ?? 'https://localhost:8443');
  },
  get issuerOrigin(): string {
    return trim(optional('KEYCLOAK_ISSUER_ORIGIN') ?? 'https://keycloak:8443');
  },
  get admin(): string | null {
    return optional('KEYCLOAK_ADMIN');
  },
  get adminPassword(): string | null {
    return optional('KEYCLOAK_ADMIN_PASSWORD');
  },
};

export const KEYCLOAK_WAIT = 'needs KEYCLOAK_ADMIN and KEYCLOAK_ADMIN_PASSWORD (the Phase 5 test overlay\'s Keycloak)';

/** Skips the case unless Keycloak's admin and the DNS stand-in are set. */
export function needsKeycloakAndDns(): void {
  test.skip(keycloak.admin === null || keycloak.adminPassword === null, KEYCLOAK_WAIT);
  test.skip(dnsStandIn === null, 'needs DNS_STAND_IN_URL: a node-bound provider speaks only for verified domains (spec R15)');
}

function toKeycloak(url: string): string {
  return url.startsWith(keycloak.issuerOrigin) ? `${keycloak.url}${url.slice(keycloak.issuerOrigin.length)}` : url;
}

export interface Realm {
  readonly name: string;
  readonly issuer: string;
  readonly clientId: string;
  readonly clientSecret: string;
}

export interface IdpUser {
  readonly username: string;
  readonly email: string;
  readonly password: string;
}

export class Keycloak {
  private constructor(
    private readonly request: APIRequestContext,
    private readonly playwright: PlaywrightWorkerArgs['playwright'],
    private token: string,
  ) {}

  static async open(playwright: PlaywrightWorkerArgs['playwright']): Promise<Keycloak> {
    const kc = new Keycloak(await playwright.request.newContext({ ignoreHTTPSErrors: true }), playwright, '');
    await kc.login();
    return kc;
  }

  private async login(): Promise<void> {
    const answer = await this.request.post(`${keycloak.url}/realms/master/protocol/openid-connect/token`, {
      form: { grant_type: 'password', client_id: 'admin-cli', username: String(keycloak.admin), password: String(keycloak.adminPassword) },
      failOnStatusCode: false,
    });
    expect(answer.status(), "Keycloak's admin token").toBe(200);
    const body: unknown = await answer.json();
    this.token = isRecord(body) ? String(body.access_token) : '';
  }

  private async call(method: 'POST' | 'DELETE', path: string, body?: unknown): Promise<number> {
    const send = () =>
      this.request.fetch(`${keycloak.url}/admin${path}`, {
        method,
        headers: { Authorization: `Bearer ${this.token}`, ...(body === undefined ? {} : { 'Content-Type': 'application/json' }) },
        data: body === undefined ? undefined : JSON.stringify(body),
        failOnStatusCode: false,
      });
    let answer = await send();
    if (answer.status() === 401) {
      await this.login();
      answer = await send();
    }
    return answer.status();
  }

  /** A realm with one confidential client whose redirect URI is `redirectUri`. */
  async realm(redirectUri: string): Promise<Realm> {
    const name = unique('acc-p909');
    expect(await this.call('POST', '/realms', { realm: name, enabled: true, sslRequired: 'external' }), `create realm ${name}`).toBe(201);
    const clientSecret = registerSecret(randomBytes(24).toString('base64url'));
    const realm = { name, issuer: `${keycloak.issuerOrigin}/realms/${name}`, clientId: 'kelta', clientSecret };
    const client = await this.call('POST', `/realms/${name}/clients`, {
      clientId: 'kelta',
      secret: clientSecret,
      publicClient: false,
      standardFlowEnabled: true,
      directAccessGrantsEnabled: false,
      redirectUris: [redirectUri],
      attributes: { 'pkce.code.challenge.method': 'S256' },
    });
    if (client !== 201) {
      await this.dropRealm(realm);
    }
    expect(client, 'create the client').toBe(201);
    return realm;
  }

  async dropRealm(realm: Realm): Promise<void> {
    expect([204, 404]).toContain(await this.call('DELETE', `/realms/${realm.name}`));
  }

  /** A user of `realm` with a verified email and a password. */
  async user(realm: Realm, email: string): Promise<IdpUser> {
    const username = unique('idp').toLowerCase();
    const password = randomBytes(18).toString('base64url');
    const made = await this.call('POST', `/realms/${realm.name}/users`, {
      username,
      email,
      emailVerified: true,
      enabled: true,
      firstName: 'Acceptance',
      lastName: 'Customer',
      requiredActions: [],
      credentials: [{ type: 'password', value: password, temporary: false }],
    });
    expect(made, `create IdP user ${username}`).toBe(201);
    return { username, email, password };
  }

  /**
   * Signs `user` in at Keycloak for the authorization URL `idp`, in a fresh cookie jar, and returns
   * the URL Keycloak redirects to (Kelta's federation callback).
   */
  async signIn(idp: string, user: IdpUser): Promise<string> {
    const jar = await this.playwright.request.newContext({ ignoreHTTPSErrors: true });
    try {
      let answer = await jar.get(toKeycloak(idp), { maxRedirects: 0, failOnStatusCode: false });
      for (let hop = 0; hop < 4 && answer.status() >= 300 && answer.status() < 400; hop++) {
        const location = String(answer.headers().location);
        if (!location.startsWith(keycloak.issuerOrigin) && !location.startsWith(keycloak.url)) {
          return location;
        }
        answer = await jar.get(toKeycloak(location), { maxRedirects: 0, failOnStatusCode: false });
      }
      const html = await answer.text();
      const action = html.match(/<form\b[^>]*\bid="kc-form-login"[^>]*\baction="([^"]+)"/)?.[1];
      expect(action, "Keycloak's login form").toBeDefined();
      const posted = await jar.post(toKeycloak(String(action).replace(/&amp;/g, '&')), {
        form: { username: user.username, password: user.password, credentialId: '' },
        maxRedirects: 0,
        failOnStatusCode: false,
      });
      expect([302, 303], "Keycloak's answer to the login").toContain(posted.status());
      return String(posted.headers().location);
    } finally {
      await jar.dispose();
    }
  }

  dispose(): Promise<void> {
    return this.request.dispose();
  }
}

// ---------------------------------------------------------------------------------------------
// Kelta's side: a provider and its method, bound to a node (spec R12).
// ---------------------------------------------------------------------------------------------

export interface NodeProvider {
  readonly id: string;
  readonly name: string;
  readonly method: string;
  readonly methodId: string;
  /** The `oidc-client` credential it names. */
  readonly credential: string;
}

/** The redirect URI of a provider: `I/federation/callback/<provider name>`. */
export function callbackPattern(issuerBase: string): string {
  return `${trim(issuerBase)}/federation/callback/*`;
}

/**
 * A credential, a provider on `realm` bound to `nodeId` (or tenant-wide with null), and an enabled
 * `oidc` method naming it, removed by `undo` in reverse. Waits for discovery.
 */
export async function nodeProvider(
  request: APIRequestContext,
  undo: Undo,
  realm: Realm,
  nodeId: string | null,
  attributes: Record<string, unknown> = {},
): Promise<NodeProvider> {
  const credential = unique('acc-oidc');
  const credentialId = await createRow(request, 'credentials', {
    name: credential,
    credentialType: 'oidc-client',
    description: 'p9/09 acceptance',
    properties: { issuer: realm.issuer, clientId: realm.clientId },
    secret: { clientSecret: realm.clientSecret },
  });
  undo.add(() => dropRow(request, 'credentials', credentialId));
  const name = unique('acc-idp');
  const binding = nodeId === null ? {} : nodeRelationship(nodeId);
  const id = await createRow(
    request,
    'oidc-providers',
    {
      name,
      displayName: `Acceptance ${realm.name}`,
      issuer: realm.issuer,
      clientId: realm.clientId,
      credential,
      linkRule: 'verified-email',
      emailTrust: 'claim',
      ...attributes,
    },
    binding,
  );
  undo.add(() => dropRow(request, 'oidc-providers', id));
  await expect
    .poll(async () => {
      const read = await call(request, admin, 'GET', `/api/oidc-providers/${id}`);
      return read.status === 200 ? resourceOf(read).attributes.discoveryStatus : null;
    }, { timeout: 30_000 })
    .toBe('discovered');
  const method = unique('acc-sso');
  const methodId = await createRow(
    request,
    'auth-methods',
    { name: method, kind: 'oidc', provider: name, position: 50, enabled: true, userTypes: ['INTERNAL'] },
    binding,
  );
  undo.add(() => dropRow(request, 'auth-methods', methodId));
  return { id, name, method, methodId, credential };
}

// ---------------------------------------------------------------------------------------------
// The sign-in page (spec R20–R22, R28).
// ---------------------------------------------------------------------------------------------

/** Follows redirects that stay on the issuer's origin and returns the first page that does not. */
export async function settle(browser: Browser, page: Page, origin: string): Promise<Page> {
  let current = page;
  for (let hop = 0; hop < 8 && current.location !== null && new URL(current.location).origin === origin; hop++) {
    current = await browser.get(current.location);
  }
  return current;
}

/** Whether the page offers the method `name` (its `section#method-<name>`). */
export function offers(page: Page, name: string): boolean {
  return new RegExp(`<section\\b[^>]*\\bid="method-${name}"`).test(page.text);
}

/** The method's start form, or null. */
export function methodForm(page: Page, name: string): Form | null {
  const section = page.text.match(new RegExp(`<section\\b[^>]*\\bid="method-${name}"[^>]*>([\\s\\S]*?)</section>`));
  return section === null ? null : formWith({ ...page, text: section[1] }, 'method');
}

/** The discovery form of spec R21 (`form#home-realm` itself, not the magic-link form), or null. */
export function homeRealmForm(page: Page): Form | null {
  const form = page.text.match(/<form\b[^>]*\bid\s*=\s*["']home-realm["'][^>]*>[\s\S]*?<\/form>/i);
  return form === null ? null : formWith({ ...page, text: form[0] }, 'email');
}

/** Whether the page carries the element `id`. */
export function hasId(page: Page, id: string): boolean {
  return new RegExp(`\\bid\\s*=\\s*["']${id}["']`).test(page.text);
}

/** The `#username` field's value, or null. */
export function usernameValue(page: Page): string | null {
  const input = page.text.match(/<input\b[^>]*\bid\s*=\s*["']username["'][^>]*>/i)?.[0];
  return input === undefined ? null : (input.match(/\svalue\s*=\s*"([^"]*)"/)?.[1] ?? null);
}

/** Whether the picker row of `assignmentId` is disabled (02 R33's "Sign in another way"); the row must be there. */
export function rowDisabled(page: Page, assignmentId: string): boolean {
  const row = page.text.match(new RegExp(`<li\\b[^>]*data-assignment="${claimId(assignmentId)}"[^>]*>`))?.[0];
  expect(row, `the picker lists ${assignmentId}`).toBeDefined();
  return /data-allowed="false"/.test(row as string);
}

/** The href of R28's other-method link for `assignmentId` (`#assignment-other-<id>`), absolute, or null. */
export function otherLink(page: Page, assignmentId: string): string | null {
  const tag = page.text.match(new RegExp(`<a\\b[^>]*\\bid="assignment-other-${claimId(assignmentId)}"[^>]*>`))?.[0];
  const href = tag?.match(/\shref\s*=\s*"([^"]*)"/)?.[1];
  return href === undefined ? null : new URL(decodeEntities(href), page.url).toString();
}
