import { credentialText, credentialRequest, generatedPassword, registerGeneratedSecret, SESSION_COOKIE as CAPTURE_SESSION_COOKIE } from '../../support/credential-results';
/**
 * P1.09a — shared environment and helpers for the identity specs in ../tests (spec:
 * kn-dev/specs/p1/09a-identity-core.md, reviewed 2026-11-01). Not a test file.
 *
 * Kelta Next only. The OIDC provider's former `@contract` cases (kn-acceptance
 * `api/tests/endpoints/oidc.spec.ts` and the sign-in ones of `identity/tests/sign-in.spec.ts`) are
 * ported into ../tests/oidc.spec.ts on this driver (kn-dev spec ops/acceptance-in-kn-dev §4).
 * Every case here needs slice 09a and skips with "runs when 09a lands" until KN_SLICES lists it
 * (gateOnIdentitySlices); a case that needs more names it.
 *
 * These suites run on kn-dev's test stack (`compose.yaml` plus `compose/overlays/test.yaml`), through the
 * real edge in the all-in-one `kn` (slice 10). Before slice 10 a test edge stood in for it (spec
 * §6, review 2026-11-01, finding 11); no test named it, so the suites are unchanged.
 *
 * The cases named "a real browser …" drive Playwright's Chromium (a browser context, not an
 * APIRequestContext), because only a browser applies the CSP (review 2026-11-01, finding 5).
 * They reach the issuer at its own origin, so they skip when AUTH_BASE_URL is set.
 *
 * Nothing install-specific is written in a test: client ids, slugs, hosts and accounts come from
 * the environment (agent guide rule 0).
 *
 * Environment, every suite:
 *   OIDC_ISSUER        required. The tenant issuer under test, exactly as its tokens carry it:
 *                      "<KELTA_AUTH_ISSUER_URI>/<slug>" (spec C1).
 *   AUTH_BASE_URL      optional. The origin the tests reach the issuer's host through, when it
 *                      is not the issuer's own (a container name on a compose network). Every
 *                      URL on the issuer's origin is fetched on this origin instead.
 *   OIDC_CLIENT_ID     required. A public PKCE client of the stack without refresh tokens: the
 *                      CLI client before Phase 5, a copy of it with `refreshTokens: false` from
 *                      Phase 5 (spec p5/19 C12; sessions.ts `cli()`).
 *   OIDC_REDIRECT_URI  required. A redirect URI that client accepts for the tenant, e.g. the CLI
 *                      client's "http://127.0.0.1:<any port>/<slug>/auth/callback". Nothing
 *                      listens there: the driver stops at the redirect.
 *   OIDC_USERNAME      required. The email of an ACTIVE INTERNAL user of the tenant who has a
 *                      password. Not a platform admin.
 *   OIDC_PASSWORD      required.
 *   API_BASE_URL       optional. "<edge>/<slug>" of the same tenant: the cases that send a token
 *                      to /api/me run with it.
 *   OIDC_ISSUER_BASE   optional. KELTA_AUTH_ISSUER_URI (default: OIDC_ISSUER without its last
 *                      path segment). The mint route of another tenant is under it.
 *   API_TOKEN          tenant admin (MANAGE_USERS, no platform-admin grant) of the OIDC_ISSUER
 *                      tenant. With API_BASE_URL, the cases that create users run.
 *   PLATFORM_BASE_URL  "<edge>/<slug of a tenant the platform admin belongs to>".
 *   PLATFORM_TOKEN     a platform admin. The platform cases skip without both.
 *   TENANT_B_ISSUER    a second tenant's issuer, with TENANT_B_USERNAME and TENANT_B_PASSWORD
 *                      of a user there and TENANT_B_REDIRECT_URI, a callback of OIDC_CLIENT_ID
 *                      for tenant B. The cross-tenant cases skip without them.
 *   OIDC_SPA_CLIENT_ID, OIDC_SPA_REDIRECT_URI
 *                      the platform SPA client and a callback it accepts (R17).
 *   OIDC_SPA_ORIGIN    optional. The `Origin` the SPA's token requests send, listed in
 *                      identity.cors.allowed-origins (spec 11 review 2026-11-01: a refresh-cookie
 *                      client once 09b lands). Default: the origin of OIDC_SPA_REDIRECT_URI.
 *   CORS_ALLOWED_ORIGIN
 *                      one origin of identity.cors.allowed-origins (R24).
 *   OIDC_LOGIN_NAME    optional. The username of the OIDC_USERNAME user (R10).
 *   DIRECT_LOGIN       "1" when the stack has direct login on: KN_IDENTITY_DIRECT_LOGIN_ALLOWED
 *                      and identity.direct-login.enabled both true (spec C17). "0" when it is
 *                      off. Unset: the direct-login cases skip.
 *   ALLOW_MUTATION     "1" runs the cases that lock accounts, create users or change a setting.
 *                      Kelta Next has no user delete: created users are deactivated at the end.
 *   MIN_FAILURE_MS     the stack's identity.sign-in.min-failure-ms (default 400, the seeded value).
 *   KN_PHASE           optional. The highest phase the stack under test has built (default 1).
 *   KN_SLICES          optional. Comma-separated Phase 1 slices the stack has built, e.g.
 *                      "01,02,03,04,05,06,07,09a". A case that needs a slice not listed skips
 *                      with "runs when … lands". Unset, or KN_PHASE 2 or later, means every
 *                      Phase 1 slice: the gate run, where nothing skips for this reason.
 *   SETTLE_MS          optional. How long a change may take to reach every replica and the edge
 *                      (default 2000).
 */
import {
  createHash,
  createHmac,
  createPublicKey,
  generateKeyPairSync,
  randomBytes,
  sign,
  verify,
} from 'node:crypto';
import {
  expect,
  test,
  type APIRequestContext,
  type APIResponse,
  type Page as BrowserPage,
  type PlaywrightWorkerArgs,
} from '@playwright/test';

export function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

function required(name: string): string {
  const value = optional(name);
  if (value === null) {
    throw new Error(`${name} is required (see README.md)`);
  }
  return value;
}

function trimBase(value: string): string {
  return value.replace(/\/+$/, '');
}

/** Read lazily, so a suite that skips never fails on a missing variable. */
export const env = {
  get issuer(): string {
    return trimBase(required('OIDC_ISSUER'));
  },
  get clientId(): string {
    return required('OIDC_CLIENT_ID');
  },
  get redirectUri(): string {
    return required('OIDC_REDIRECT_URI');
  },
  get username(): string {
    return required('OIDC_USERNAME');
  },
  get password(): string {
    return required('OIDC_PASSWORD');
  },
  get apiBase(): string | null {
    const value = optional('API_BASE_URL');
    return value === null ? null : trimBase(value);
  },
};

export const KN_PHASE = Number(optional('KN_PHASE') ?? '1');
export const SETTLE_MS = Number(optional('SETTLE_MS') ?? '2000');
export const ALLOW_MUTATION = optional('ALLOW_MUTATION') === '1';
/** The stack's identity.sign-in.min-failure-ms (review 2026-11-01, finding 8). */
export const MIN_FAILURE_MS = Number(optional('MIN_FAILURE_MS') ?? '400');
/** True, false, or null when the stack's direct-login state is not given. */
export const DIRECT_LOGIN: boolean | null =
  optional('DIRECT_LOGIN') === null ? null : optional('DIRECT_LOGIN') === '1';

// ---------------------------------------------------------------------------------------------
// What the stack has built (same rules as ../../api/support/tenancy.ts)
// ---------------------------------------------------------------------------------------------

/** "9a" and "09a" name the same slice. */
function sliceId(value: string): string {
  const id = value.trim().toLowerCase();
  return /^\d[a-z]?$/.test(id) ? `0${id}` : id;
}

const KN_SLICES = optional('KN_SLICES');
const builtSlices: ReadonlySet<string> | null =
  KN_SLICES === null ? null : new Set(KN_SLICES.split(',').map(sliceId).filter((id) => id !== ''));

/** True before the gate: KN_SLICES is set and KN_PHASE is 1. At the gate nothing skips for a slice. */
export const BEFORE_GATE = KN_PHASE < 2 && builtSlices !== null;

/** True when the stack has built every named Phase 1 slice. Unset KN_SLICES or KN_PHASE ≥ 2: all. */
export function slicesBuilt(...slices: string[]): boolean {
  if (!BEFORE_GATE || builtSlices === null) {
    return true;
  }
  return slices.every((slice) => builtSlices.has(sliceId(slice)));
}

/** The skip reason of a case the spec marks "runs when … lands" (spec §6). */
export function runsWhen(...slices: string[]): string {
  const verb = slices.length === 1 ? 'lands' : 'land';
  return `runs when ${slices.join(' / ')} ${verb} (KN_SLICES=${KN_SLICES ?? ''})`;
}

/** Skips the case (or, called at the top of a file, every case of the file) until the slices land. */
export function gateOnSlices(...slices: string[]): void {
  test.skip(!slicesBuilt(...slices), runsWhen(...slices));
}

/**
 * The slice every identity case needs: 09a (the provider). 10 is not listed: before slice 10 a
 * test edge stood in for the real one (review 2026-11-01, finding 11), and a case that needs the
 * real edge's own behavior checks `edgeChecks()`. `extra` names what the whole file needs on top.
 */
export function gateOnIdentitySlices(...extra: string[]): void {
  gateOnSlices(...extra, '09a');
}

/**
 * The slices of the API calls the fixtures make: `/api/me` is 06; users and profiles are
 * JSON:API resources of 08's generic record API (as in ../../api/support/tenancy.ts); settings
 * are 04's routes, mounted by 06.
 */
export const API_SLICES = {
  me: ['06'],
  users: ['06', '08'],
  settings: ['04', '06'],
  platformAdmins: ['06'],
} as const;

/** Skip reasons, so every case that waits on the same thing says it the same way. */
export const WAITS = {
  admin: 'needs API_BASE_URL and API_TOKEN: a tenant admin of the OIDC_ISSUER tenant',
  platform: 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN: a platform admin',
  tenantB: 'needs TENANT_B_ISSUER, TENANT_B_USERNAME, TENANT_B_PASSWORD and TENANT_B_REDIRECT_URI',
  spa: 'needs OIDC_SPA_CLIENT_ID and OIDC_SPA_REDIRECT_URI: the platform SPA client',
  cors: 'needs CORS_ALLOWED_ORIGIN: one origin of identity.cors.allowed-origins',
  directLogin:
    'needs DIRECT_LOGIN: "1" when the stack has direct login on (KN_IDENTITY_DIRECT_LOGIN_ALLOWED=true and the ' +
    'platform setting identity.direct-login.enabled true, which no stack can set until kn-core installs module ' +
    'setting definitions: kn-dev spec p1/09a §9, item 2), "0" when it is off',
  mutation: 'locks accounts, creates users or changes a setting; set ALLOW_MUTATION=1 on a throwaway stack',
  realBrowser: 'a real browser reaches the issuer at its own origin: unset AUTH_BASE_URL',
  loginName: 'needs OIDC_LOGIN_NAME: the username of the OIDC_USERNAME user',
} as const;

// ---------------------------------------------------------------------------------------------
// Values
// ---------------------------------------------------------------------------------------------

/** A JSON Web Key as a JWKS serves it: the key's members and its `kid`. */
export type Jwk = JsonWebKey & { readonly kid?: string };

export const UUID_PATTERN = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

export function randomToken(bytes = 16): string {
  return randomBytes(bytes).toString('base64url');
}

/** A PKCE verifier: 32 random bytes, base64url (43 characters, RFC 7636 §4.1). */
export function newVerifier(): string {
  const verifier = randomBytes(32).toString('base64url');
  registerGeneratedSecret(verifier);
  return verifier;
}

/** The S256 challenge of a verifier. */
export function s256(verifier: string): string {
  return createHash('sha256').update(verifier, 'ascii').digest('base64url');
}

/**
 * A password that passes the seeded rules (length, the common-password list, personal data).
 */
export function newPassword(): string {
  return generatedPassword();
}

/** An email no other run uses, at the reserved `example.com` domain (RFC 2606). */
export function uniqueEmail(prefix = 'acc-p109a'): string {
  return `${prefix}-${Date.now().toString(36)}${randomBytes(3).toString('hex')}@example.com`;
}

/** The last path segment of an issuer: the tenant slug on Kelta Next (spec C1). */
export function slugOf(issuer: string): string {
  const segments = new URL(issuer).pathname.split('/').filter((s) => s !== '');
  const slug = segments.at(-1);
  if (slug === undefined) {
    throw new Error(`${issuer} has no path: not a Kelta Next tenant issuer`);
  }
  return slug;
}

async function sleep(ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

/** Calls `check` every 200 ms until it returns true or SETTLE_MS passes. */
export async function eventually(what: string, check: () => Promise<boolean>, boundMs = SETTLE_MS): Promise<void> {
  const deadline = Date.now() + boundMs;
  while (!(await check())) {
    if (Date.now() > deadline) {
      throw new Error(`${what}: not within ${boundMs} ms`);
    }
    await sleep(200);
  }
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

// ---------------------------------------------------------------------------------------------
// Reaching the issuer
// ---------------------------------------------------------------------------------------------

/**
 * The URL to fetch for a URL on the issuer's origin: the same path and query on AUTH_BASE_URL
 * when it is set. Any other URL is returned unchanged.
 */
export function reach(url: string, issuer = env.issuer): string {
  const via = optional('AUTH_BASE_URL');
  if (via === null) {
    return url;
  }
  const target = new URL(url);
  if (target.origin !== new URL(issuer).origin) {
    return url;
  }
  return `${new URL(via).origin}${target.pathname}${target.search}`;
}

export interface Discovery {
  readonly issuer: string;
  readonly authorization_endpoint: string;
  readonly token_endpoint: string;
  readonly jwks_uri: string;
  readonly userinfo_endpoint: string;
  readonly [key: string]: unknown;
}

export interface Fetched {
  readonly status: number;
  readonly headers: Record<string, string>;
  readonly text: string;
  readonly json: Record<string, unknown>;
}

async function fetched(response: APIResponse): Promise<Fetched> {
  const text = await credentialText(response);
  let json: Record<string, unknown> = {};
  try {
    const parsed: unknown = JSON.parse(text);
    json = isRecord(parsed) ? parsed : { value: parsed };
  } catch {
    json = {};
  }
  return { status: response.status(), headers: response.headers(), text, json };
}

export async function getDiscovery(
  request: APIRequestContext,
  issuer = env.issuer,
  headers: Record<string, string> = {},
): Promise<{ response: Fetched; document: Discovery }> {
  const response = await fetched(
    await credentialRequest(reach(`${issuer}/.well-known/openid-configuration`, issuer), () => request.get(reach(`${issuer}/.well-known/openid-configuration`, issuer), {
      headers: { Accept: 'application/json', ...headers },
      failOnStatusCode: false,
      maxRedirects: 0,
    }), "GET"),
  );
  expect(response.status, `discovery of ${issuer}: ${response.text.slice(0, 300)}`).toBe(200);
  return { response, document: response.json as unknown as Discovery };
}

export async function getJwks(request: APIRequestContext, issuer = env.issuer): Promise<Jwk[]> {
  const { document } = await getDiscovery(request, issuer);
  const response = await fetched(
    await credentialRequest(reach(document.jwks_uri, issuer), () => request.get(reach(document.jwks_uri, issuer), { failOnStatusCode: false, maxRedirects: 0 }), "GET"),
  );
  expect(response.status, response.text.slice(0, 300)).toBe(200);
  const keys = response.json.keys;
  expect(Array.isArray(keys), response.text.slice(0, 300)).toBe(true);
  return (keys as unknown[]).filter(isRecord) as Jwk[];
}

// ---------------------------------------------------------------------------------------------
// A browser: its own cookies, no redirects followed
// ---------------------------------------------------------------------------------------------

export interface Page {
  /** The URL fetched, on the issuer's origin. */
  readonly url: string;
  readonly status: number;
  readonly headers: Record<string, string>;
  /** The Location header resolved against `url`, or null. */
  readonly location: string | null;
  readonly text: string;
  readonly title: string | null;
}

export interface Form {
  /** Absolute action URL, on the issuer's origin. */
  readonly action: string;
  readonly method: string;
  /** Every hidden input with its value: `auth_request` and `authorize_url` on Kelta Next. */
  readonly hidden: Record<string, string>;
  /** The name of every input. */
  readonly inputs: readonly string[];
  /** The raw markup of each input, by name. */
  readonly markup: Readonly<Record<string, string>>;
}

/** Decodes the HTML entities a template engine writes in attribute values and text. */
export function decodeEntities(value: string): string {
  return value
    .replace(/&quot;/g, '"')
    .replace(/&#0*39;|&apos;/g, "'")
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&#x2F;|&#47;/gi, '/')
    .replace(/&#x3D;|&#61;/gi, '=')
    .replace(/&amp;/g, '&');
}

/** An attribute of a tag, or null. */
export function attr(tag: string, name: string): string | null {
  const match = tag.match(new RegExp(`(?:^|\\s)${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)'|([^\\s>]+))`, 'i'));
  if (match === null) {
    return null;
  }
  return decodeEntities(match[1] ?? match[2] ?? match[3] ?? '');
}

/** The first form of the page that has an input named `field`, or null. */
export function formWith(page: Page, field: string): Form | null {
  for (const match of page.text.matchAll(/<form\b([^>]*)>([\s\S]*?)<\/form>/gi)) {
    const inputs = [...match[2].matchAll(/<input\b[^>]*>/gi)].map((m) => m[0]);
    const markup: Record<string, string> = {};
    const hidden: Record<string, string> = {};
    for (const input of inputs) {
      const name = attr(input, 'name');
      if (name === null) {
        continue;
      }
      markup[name] = input;
      if ((attr(input, 'type') ?? '').toLowerCase() === 'hidden') {
        hidden[name] = attr(input, 'value') ?? '';
      }
    }
    if (!(field in markup)) {
      continue;
    }
    const action = new URL(attr(` ${match[1]}`, 'action') ?? '', page.url).toString();
    return { action, method: (attr(` ${match[1]}`, 'method') ?? 'get').toLowerCase(), hidden, inputs: Object.keys(markup), markup };
  }
  return null;
}

export type Cookie = Awaited<ReturnType<APIRequestContext['storageState']>>['cookies'][number];

/** A session cookie's name (review 2026-11-01, findings 10 and 13). The notice cookie ends in `-notice`. */
export const SESSION_COOKIE = CAPTURE_SESSION_COOKIE;

export class Browser {
  private constructor(
    readonly request: APIRequestContext,
    readonly issuer: string,
  ) {}

  /** A browser with its own cookie jar, for the issuer (default OIDC_ISSUER). */
  static async open(playwright: PlaywrightWorkerArgs['playwright'], issuer = env.issuer): Promise<Browser> {
    return new Browser(await playwright.request.newContext({ ignoreHTTPSErrors: optional('AUTH_INSECURE_TLS') === '1' }), issuer);
  }

  private async page(url: string, response: APIResponse): Promise<Page> {
    const headers = response.headers();
    const text = await credentialText(response);
    const location = headers.location === undefined ? null : new URL(headers.location, url).toString();
    return {
      url,
      status: response.status(),
      headers,
      location,
      text,
      title: text.match(/<title>([^<]*)<\/title>/i)?.[1]?.trim() ?? null,
    };
  }

  async get(url: string, headers: Record<string, string> = {}): Promise<Page> {
    const response = await credentialRequest(reach(url, this.issuer), () => this.request.get(reach(url, this.issuer), {
      headers: { Accept: 'text/html', ...headers },
      maxRedirects: 0,
      failOnStatusCode: false,
    }), "GET");
    return this.page(url, response);
  }

  async postForm(url: string, form: Record<string, string>, headers: Record<string, string> = {}): Promise<Page> {
    const send = () => credentialRequest(reach(url, this.issuer), () => this.request.post(reach(url, this.issuer), {
      form,
      headers: { Accept: 'text/html', ...headers },
      maxRedirects: 0,
      failOnStatusCode: false,
    }), "POST");
    let response = await send();
    // p2/11: an attempt holds its address permit through the failure floor, so a fast run meets
    // admission's 503. A client waits Retry-After and asks again; admission decided nothing.
    for (let waits = 0; waits < 5 && response.status() === 503 && response.headers()['retry-after']; waits += 1) {
      await new Promise((resolve) => setTimeout(resolve, Number(response.headers()['retry-after']) * 1000));
      response = await send();
    }
    return this.page(url, response);
  }

  /** The value of a cookie this browser holds, or null. */
  async cookie(name: string): Promise<string | null> {
    const state = await this.request.storageState();
    return state.cookies.find((c) => c.name === name)?.value ?? null;
  }

  /** Every cookie this browser holds, with its attributes. */
  async cookies(): Promise<Cookie[]> {
    return (await this.request.storageState()).cookies;
  }

  /**
   * The session cookie of this browser's tenant, or null (spec Sessions, Q18): named
   * `__Host-<cookie-name>-<tenant id>` on an https issuer, `<cookie-name>-<tenant id>` on http.
   */
  async sessionCookie(): Promise<Cookie | null> {
    const matching = (await this.cookies()).filter((c) => SESSION_COOKIE.test(c.name));
    expect(matching.length, `at most one session cookie: ${matching.map((c) => c.name).join(', ')}`).toBeLessThanOrEqual(1);
    return matching[0] ?? null;
  }

  dispose(): Promise<void> {
    return this.request.dispose();
  }
}

// ---------------------------------------------------------------------------------------------
// The authorization code flow
// ---------------------------------------------------------------------------------------------

export interface AuthorizeParams {
  readonly clientId: string;
  readonly redirectUri: string;
  readonly scope: string;
  readonly state: string;
  readonly nonce: string;
  /** Null leaves code_challenge out. */
  readonly codeChallenge: string | null;
  /** Null leaves code_challenge_method out. */
  readonly codeChallengeMethod: string | null;
  /** Further parameters, appended in order (a repeated name is sent twice). */
  readonly extra: ReadonlyArray<readonly [string, string]>;
}

export function defaultParams(verifier: string, overrides: Partial<AuthorizeParams> = {}): AuthorizeParams {
  return {
    clientId: env.clientId,
    redirectUri: env.redirectUri,
    scope: 'openid profile email',
    state: randomToken(),
    nonce: randomToken(),
    codeChallenge: s256(verifier),
    codeChallengeMethod: 'S256',
    extra: [],
    ...overrides,
  };
}

export function authorizeUrl(discovery: Discovery, params: AuthorizeParams): string {
  const query = new URLSearchParams();
  query.append('response_type', 'code');
  query.append('client_id', params.clientId);
  query.append('redirect_uri', params.redirectUri);
  query.append('scope', params.scope);
  query.append('state', params.state);
  query.append('nonce', params.nonce);
  if (params.codeChallenge !== null) {
    query.append('code_challenge', params.codeChallenge);
  }
  if (params.codeChallengeMethod !== null) {
    query.append('code_challenge_method', params.codeChallengeMethod);
  }
  for (const [name, value] of params.extra) {
    query.append(name, value);
  }
  return `${discovery.authorization_endpoint}?${query.toString()}`;
}

/** True when `location` goes to the redirect URI (same origin and path). */
export function isRedirectTo(location: string, redirectUri: string): boolean {
  const target = new URL(location);
  const expected = new URL(redirectUri);
  return target.origin === expected.origin && target.pathname === expected.pathname;
}

export interface Credentials {
  readonly username: string;
  readonly password: string;
}

export interface AuthorizeResult {
  /** The redirect to the client, or null when the flow stopped on a page. */
  readonly callback: URL | null;
  /** The last response on the auth host. */
  readonly last: Page;
  /** Whether the password form was shown. */
  readonly sawForm: boolean;
}

/**
 * Starts at `url` and follows redirects on the auth host, as a browser does, until one goes to
 * the redirect URI. When the password form shows and `credentials` is given, signs in once with
 * every hidden field of the form (today's `_csrf`; Kelta Next's `auth_request`).
 */
export async function runAuthorize(
  browser: Browser,
  url: string,
  redirectUri: string,
  credentials: Credentials | null,
): Promise<AuthorizeResult> {
  let next = url;
  let sawForm = false;
  for (let hop = 0; hop < 12; hop++) {
    const page = await browser.get(next);
    if (page.location !== null) {
      if (isRedirectTo(page.location, redirectUri)) {
        return { callback: new URL(page.location), last: page, sawForm };
      }
      next = page.location;
      continue;
    }
    const form = formWith(page, 'password');
    if (form === null || credentials === null || sawForm) {
      return { callback: null, last: page, sawForm: sawForm || form !== null };
    }
    sawForm = true;
    const posted = await browser.postForm(form.action, {
      ...form.hidden,
      username: credentials.username,
      password: credentials.password,
    });
    if (posted.location === null) {
      return { callback: null, last: posted, sawForm };
    }
    if (isRedirectTo(posted.location, redirectUri)) {
      return { callback: new URL(posted.location), last: posted, sawForm };
    }
    next = posted.location;
  }
  throw new Error(`more than 12 redirects from ${url}`);
}

/**
 * Where a sign-in post leads. A successful post redirects to the client at once (spec 09a,
 * Headers: "a successful sign-in post ends in a redirect to the client's origin"); a restart
 * redirects back to the authorization endpoint, which `runAuthorize` follows.
 */
export async function afterPost(browser: Browser, posted: Page, redirectUri: string): Promise<AuthorizeResult> {
  expect(posted.location, `the post redirects; got ${posted.status}: ${posted.text.slice(0, 200)}`).not.toBeNull();
  const location = posted.location as string;
  if (isRedirectTo(location, redirectUri)) {
    return { callback: new URL(location), last: posted, sawForm: false };
  }
  return runAuthorize(browser, location, redirectUri, null);
}

export interface CodeFlow {
  readonly params: AuthorizeParams;
  readonly verifier: string;
  readonly callback: URL;
  readonly code: string;
  readonly sawForm: boolean;
}

/** A full sign-in up to the code. Fails the test when no code comes back. */
export async function codeFlow(
  browser: Browser,
  overrides: Partial<AuthorizeParams> = {},
  credentials: Credentials = { username: env.username, password: env.password },
): Promise<CodeFlow> {
  const { document } = await getDiscovery(browser.request, browser.issuer);
  const verifier = newVerifier();
  const params = defaultParams(verifier, overrides);
  const result = await runAuthorize(browser, authorizeUrl(document, params), params.redirectUri, credentials);
  expect(result.callback, `no redirect to the client; last page ${result.last.status}: ${result.last.text.slice(0, 300)}`).not.toBeNull();
  const callback = result.callback as URL;
  const code = callback.searchParams.get('code');
  expect(code, `callback without a code: ${callback.search}`).not.toBeNull();
  return { params, verifier, callback, code: code as string, sawForm: result.sawForm };
}

export async function tokenRequest(
  request: APIRequestContext,
  form: Record<string, string>,
  issuer = env.issuer,
  headers: Record<string, string> = {},
): Promise<Fetched> {
  const { document } = await getDiscovery(request, issuer);
  return fetched(
    await credentialRequest(reach(document.token_endpoint, issuer), () => request.post(reach(document.token_endpoint, issuer), {
      form,
      headers: { Accept: 'application/json', ...headers },
      failOnStatusCode: false,
      maxRedirects: 0,
    }), "POST"),
  );
}

/**
 * Redeems a code flow's code with its verifier; `overrides` replaces form fields; `headers` adds
 * request headers (an `Origin`, spec 11 review 2026-11-01).
 */
export async function redeem(
  request: APIRequestContext,
  flow: CodeFlow,
  overrides: Record<string, string> = {},
  issuer = env.issuer,
  headers: Record<string, string> = {},
): Promise<Fetched> {
  return tokenRequest(
    request,
    {
      grant_type: 'authorization_code',
      code: flow.code,
      redirect_uri: flow.params.redirectUri,
      client_id: flow.params.clientId,
      code_verifier: flow.verifier,
      ...overrides,
    },
    issuer,
    headers,
  );
}

export interface Tokens {
  readonly accessToken: string;
  readonly idToken: string;
  readonly response: Fetched;
}

/** Signs in and redeems the code; fails the test on any error. */
export async function signIn(
  browser: Browser,
  overrides: Partial<AuthorizeParams> = {},
  credentials?: Credentials,
): Promise<Tokens & { flow: CodeFlow }> {
  const flow = await codeFlow(browser, overrides, credentials);
  const response = await redeem(browser.request, flow, {}, browser.issuer);
  expect(response.status, response.text.slice(0, 300)).toBe(200);
  return {
    flow,
    accessToken: String(response.json.access_token),
    idToken: String(response.json.id_token),
    response,
  };
}

export async function userinfo(
  request: APIRequestContext,
  accessToken: string,
  method: 'GET' | 'POST' = 'GET',
  issuer = env.issuer,
): Promise<Fetched> {
  const { document } = await getDiscovery(request, issuer);
  const url = reach(document.userinfo_endpoint, issuer);
  const options = { headers: { Authorization: `Bearer ${accessToken}`, Accept: 'application/json' }, failOnStatusCode: false, maxRedirects: 0 };
  return fetched(method === 'GET' ? await credentialRequest(url, () => request.get(url, options), "GET") : await credentialRequest(url, () => request.post(url, options), "POST"));
}

// ---------------------------------------------------------------------------------------------
// JWTs
// ---------------------------------------------------------------------------------------------

export interface Jwt {
  readonly header: Record<string, unknown>;
  readonly claims: Record<string, unknown>;
  readonly signingInput: string;
  readonly signature: Buffer;
}

export function decodeJwt(token: string): Jwt {
  const parts = token.split('.');
  expect(parts.length, 'a compact JWS has three parts').toBe(3);
  const json = (part: string): Record<string, unknown> => {
    const parsed: unknown = JSON.parse(Buffer.from(part, 'base64url').toString('utf8'));
    if (!isRecord(parsed)) {
      throw new Error('a JWT part is not a JSON object');
    }
    return parsed;
  };
  return {
    header: json(parts[0]),
    claims: json(parts[1]),
    signingInput: `${parts[0]}.${parts[1]}`,
    signature: Buffer.from(parts[2], 'base64url'),
  };
}

/** True when an RS256 JWT verifies with the key of its `kid` in `keys`. */
export function verifiesWith(jwt: Jwt, keys: readonly Jwk[]): boolean {
  if (jwt.header.alg !== 'RS256') {
    return false;
  }
  const key = keys.find((k) => k.kid === jwt.header.kid);
  if (key === undefined) {
    return false;
  }
  return verify('RSA-SHA256', Buffer.from(jwt.signingInput, 'ascii'), createPublicKey({ key, format: 'jwk' }), jwt.signature);
}

/** `aud` as a list: RFC 7519 allows a string or an array. */
export function audiences(claims: Record<string, unknown>): string[] {
  const aud = claims.aud;
  return Array.isArray(aud) ? aud.map(String) : typeof aud === 'string' ? [aud] : [];
}

function encodeJwt(header: Record<string, unknown>, claims: Record<string, unknown>, signer: (input: string) => Buffer): string {
  const input = `${Buffer.from(JSON.stringify(header)).toString('base64url')}.${Buffer.from(JSON.stringify(claims)).toString('base64url')}`;
  return `${input}.${signer(input).toString('base64url')}`;
}

/**
 * Forged copies of a real access token, each of which bearer verification must refuse (review
 * 2026-11-01, finding 1): the same claims, re-signed in a way only an attacker could.
 */
export function forgedTokens(accessToken: string, keys: readonly Jwk[]): Record<string, string> {
  const real = decodeJwt(accessToken);
  const kid = String(real.header.kid);
  const key = keys.find((k) => k.kid === kid);
  if (key === undefined) {
    throw new Error(`the access token's kid ${kid} is not in the JWKS`);
  }
  // HS256 keyed with the public key's PEM: the classic algorithm-confusion attack
  const pem = createPublicKey({ key, format: 'jwk' }).export({ type: 'spki', format: 'pem' }).toString();
  const other = generateKeyPairSync('rsa', { modulusLength: 2048 });
  return {
    'alg none': encodeJwt({ alg: 'none', typ: 'at+jwt' }, real.claims, () => Buffer.alloc(0)),
    HS256: encodeJwt({ kid, alg: 'HS256', typ: 'at+jwt' }, real.claims, (input) => createHmac('sha256', pem).update(input).digest()),
    'unknown kid': encodeJwt({ kid: `acc-${randomToken(6)}`, alg: 'RS256', typ: 'at+jwt' }, real.claims, (input) =>
      sign('RSA-SHA256', Buffer.from(input, 'ascii'), other.privateKey),
    ),
    'known kid, other key': encodeJwt({ kid, alg: 'RS256', typ: 'at+jwt' }, real.claims, (input) =>
      sign('RSA-SHA256', Buffer.from(input, 'ascii'), other.privateKey),
    ),
  };
}

// ---------------------------------------------------------------------------------------------
// Kelta Next API fixtures (JSON:API through the edge)
// ---------------------------------------------------------------------------------------------

export interface ApiClient {
  readonly label: string;
  readonly base: string;
  readonly token: string | null;
}

function client(label: string, baseVar: string, tokenVar: string): ApiClient | null {
  const base = optional(baseVar);
  const token = optional(tokenVar);
  return base === null || token === null ? null : { label, base: trimBase(base), token };
}

export const admin: ApiClient | null = client('tenant admin', 'API_BASE_URL', 'API_TOKEN');
export const platform: ApiClient | null = client('platform admin', 'PLATFORM_BASE_URL', 'PLATFORM_TOKEN');

export function need<T>(value: T | null, reason: string): T {
  test.skip(value === null, reason);
  return value as T;
}

/**
 * The tenant admin, for a case that creates users: skips until the users API lands (06, 08),
 * without API_BASE_URL and API_TOKEN, or without ALLOW_MUTATION.
 */
export function adminForMutation(): ApiClient {
  gateOnSlices(...API_SLICES.users);
  const api = need(admin, WAITS.admin);
  test.skip(!ALLOW_MUTATION, WAITS.mutation);
  return api;
}

/** The platform admin, for a case that changes a platform setting or a grant; `slices` are its routes'. */
export function platformForMutation(...slices: string[]): ApiClient {
  gateOnSlices(...slices);
  const api = need(platform, WAITS.platform);
  test.skip(!ALLOW_MUTATION, WAITS.mutation);
  return api;
}

export interface ApiResult {
  readonly status: number;
  readonly headers: Record<string, string>;
  readonly body: Record<string, unknown>;
}

export async function call(
  request: APIRequestContext,
  api: ApiClient,
  method: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE',
  path: string,
  body?: unknown,
): Promise<ApiResult> {
  const headers: Record<string, string> = { Accept: 'application/vnd.api+json' };
  if (api.token !== null) {
    headers.Authorization = `Bearer ${api.token}`;
  }
  if (body !== undefined) {
    headers['Content-Type'] = 'application/vnd.api+json';
  }
  const response = await credentialRequest(`${api.base}${path}`, () => request.fetch(`${api.base}${path}`, {
    method,
    headers,
    data: body === undefined ? undefined : JSON.stringify(body),
    failOnStatusCode: false,
  }), method);
  const result = await fetched(response);
  return { status: result.status, headers: result.headers, body: result.json };
}

export function errorCodes(result: ApiResult): string[] {
  const errors = result.body.errors;
  return Array.isArray(errors) ? errors.filter(isRecord).map((e) => String(e.code)) : [];
}

/** The caller as `GET /api/me` answers it: the `principals` resource (spec p2/40 → `/api/me`). */
export interface Principal {
  /** The user id. */
  readonly id: string;
  readonly attributes: Record<string, unknown>;
  /** `relationships.profile.data.id`; null without a profile. */
  readonly profileId: string | null;
  /** `relationships.tenant.data.id`. */
  readonly tenantId: string | null;
}

function linkedId(relationships: Record<string, unknown>, name: string): string | null {
  const relationship = relationships[name];
  const data = isRecord(relationship) ? relationship.data : null;
  return isRecord(data) && typeof data.id === 'string' ? data.id : null;
}

/** `GET /api/me` of a bearer token on API_BASE_URL. */
export async function identityOf(request: APIRequestContext, accessToken: string): Promise<Principal> {
  const base = env.apiBase;
  if (base === null) {
    throw new Error('API_BASE_URL is required for /api/me');
  }
  const result = await call(request, { label: 'token', base, token: accessToken }, 'GET', '/api/me');
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const data = isRecord(result.body.data) ? result.body.data : {};
  expect(data.type, JSON.stringify(result.body)).toBe('principals');
  const relationships = isRecord(data.relationships) ? data.relationships : {};
  return {
    id: typeof data.id === 'string' ? data.id : '',
    attributes: isRecord(data.attributes) ? data.attributes : {},
    profileId: linkedId(relationships, 'profile'),
    tenantId: linkedId(relationships, 'tenant'),
  };
}

/** Creates a user of the admin's tenant with the profile named `profile`; returns id and email. */
export async function createUser(
  request: APIRequestContext,
  api: ApiClient,
  profile = 'Standard User',
  options: { userType?: 'INTERNAL' | 'PORTAL' } = {},
): Promise<{ id: string; email: string; identityWorkId?: string; identityWorkGeneration?: string }> {
  const profiles = await call(request, api, 'GET', `/api/profiles?filter[name][eq]=${encodeURIComponent(profile)}`);
  expect(profiles.status, JSON.stringify(profiles.body)).toBe(200);
  const rows = profiles.body.data;
  expect(Array.isArray(rows) && rows.length === 1, `one profile named ${profile}`).toBe(true);
  const profileId = String((rows as Record<string, unknown>[])[0].id);
  const email = uniqueEmail();
  const created = await call(request, api, 'POST', '/api/users', {
    // spec p2/40 D6: a reference field is a relationship only
    data: {
      type: 'users',
      attributes: { email, firstName: 'Acceptance', lastName: 'User', ...options },
      relationships: { profileId: { data: { type: 'profiles', id: profileId } } },
    },
  });
  expect(created.status, JSON.stringify(created.body)).toBe(201);
  const data = created.body.data;
  const meta = isRecord(data) && isRecord(data.meta) ? data.meta : {};
  const work = isRecord(meta.identityWork) ? meta.identityWork : {};
  return { id: String(isRecord(data) ? data.id : ''), email,
    ...(typeof work.id === 'string' ? { identityWorkId: work.id } : {}),
    ...(typeof work.subjectGeneration === 'string' ? { identityWorkGeneration: work.subjectGeneration } : {}) };
}

export async function setUserStatus(request: APIRequestContext, api: ApiClient, id: string, status: string): Promise<ApiResult> {
  return call(request, api, 'PATCH', `/api/users/${id}`, { data: { type: 'users', id, attributes: { status } } });
}

/** The issuer base: OIDC_ISSUER_BASE, or OIDC_ISSUER without its last path segment. */
export function issuerBase(): string {
  return trimBase(optional('OIDC_ISSUER_BASE') ?? env.issuer.replace(/\/[^/]+$/, ''));
}

/** The tenant issuer of an API client's tenant: the issuer base plus the slug of its base URL. */
export function issuerOf(api: ApiClient): string {
  return `${issuerBase()}/${slugOf(api.base)}`;
}

/**
 * `POST I/claim-links` (spec "Claim links", mint route), through the caller's own tenant issuer
 * with its bearer token. A platform admin names another tenant with `tenantId`. `headers` adds
 * request headers (an `Origin`, spec 11 review 2026-11-01).
 */
export async function mintClaimLink(
  request: APIRequestContext,
  api: ApiClient,
  userId: string,
  tenantId?: string,
  headers: Record<string, string> = {},
): Promise<ApiResult> {
  const attributes: Record<string, string> = { userId };
  if (tenantId !== undefined) {
    attributes.tenantId = tenantId;
  }
  const issuer = issuerOf(api);
  const response = await credentialRequest(reach(`${issuer}/claim-links`, issuer), () => request.post(reach(`${issuer}/claim-links`, issuer), {
    data: JSON.stringify({ data: { type: 'claim-links', attributes } }),
    headers: {
      Accept: 'application/vnd.api+json',
      'Content-Type': 'application/vnd.api+json',
      ...(api.token === null ? {} : { Authorization: `Bearer ${api.token}` }),
      ...headers,
    },
    failOnStatusCode: false,
    maxRedirects: 0,
  }), "POST");
  const result = await fetched(response);
  return { status: result.status, headers: result.headers, body: result.json };
}

/** The `url` attribute of a mint answer. */
export function claimUrlOf(result: ApiResult): string {
  expect(result.status, JSON.stringify(result.body)).toBe(201);
  const data = result.body.data;
  const url = isRecord(data) && isRecord(data.attributes) ? data.attributes.url : undefined;
  expect(typeof url, JSON.stringify(result.body)).toBe('string');
  return String(url);
}

/**
 * Opens a claim URL as a browser does and posts the form: the token comes from the fragment,
 * which never goes to the server (spec "Claim links", URL).
 */
export async function redeemClaimLink(
  browser: Browser,
  claimUrl: string,
  password: string,
  confirm = password,
): Promise<{ page: Page; form: Page }> {
  const url = new URL(claimUrl);
  const token = url.hash.replace(/^#/, '');
  url.hash = '';
  // The link was minted by one replica; another may not have the new tenant yet (config
  // changes broadcast, ROADMAP rule 3), so the page waits for it.
  let form = await browser.get(url.toString());
  await eventually('every replica knows the tenant of the claim link', async () => {
    if (form.status !== 404 || !form.text.includes('TENANT_NOT_FOUND')) {
      return true;
    }
    form = await browser.get(url.toString());
    return form.status !== 404;
  });
  expect(form.status, form.text.slice(0, 300)).toBe(200);
  const fields = formWith(form, 'newPassword');
  expect(fields, 'the claim page has a newPassword form').not.toBeNull();
  const page = await browser.postForm((fields as Form).action, {
    ...(fields as Form).hidden,
    token,
    newPassword: password,
    confirmPassword: confirm,
  });
  return { page, form };
}

/**
 * Gives a new user a password through a claim link minted by `api`, and returns it. This is
 * the `claimUser()` the P1.06 drafts wait for (their WAITS.claimLink).
 */
export async function claimUser(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  api: ApiClient,
  userId: string,
  issuer = env.issuer,
): Promise<string> {
  const password = newPassword();
  const browser = await Browser.open(playwright, issuer);
  try {
    const { page } = await redeemClaimLink(browser, claimUrlOf(await mintClaimLink(request, api, userId)), password);
    expect(page.status, page.text.slice(0, 300)).toBe(200);
  } finally {
    await browser.dispose();
  }
  return password;
}

/** The id of the value of `key` stored at `scope`, from `GET /api/admin/setting-values?filter[key]=…` (spec p2/40 → Settings). */
export async function settingValueId(
  request: APIRequestContext,
  api: ApiClient,
  key: string,
  scope: 'platform' | 'tenant',
): Promise<string | null> {
  const result = await call(request, api, 'GET', `/api/admin/setting-values?filter%5Bkey%5D=${encodeURIComponent(key)}`);
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const rows = Array.isArray(result.body.data) ? result.body.data.filter(isRecord) : [];
  const row = rows.find((r) => isRecord(r.attributes) && r.attributes.key === key && r.attributes.scope === scope);
  return row !== undefined && typeof row.id === 'string' ? row.id : null;
}

/**
 * Stores `value` for `key` at `scope`: `PATCH /api/admin/setting-values/{id}` of the stored value
 * (`200`), else `POST /api/admin/setting-values` (`201`). A refused value answers the write's error.
 */
export async function putSetting(
  request: APIRequestContext,
  api: ApiClient,
  key: string,
  scope: 'platform' | 'tenant',
  value: unknown,
): Promise<ApiResult> {
  const id = await settingValueId(request, api, key, scope);
  if (id !== null) {
    return call(request, api, 'PATCH', `/api/admin/setting-values/${encodeURIComponent(id)}`, {
      data: { type: 'setting-values', id, attributes: { value } },
    });
  }
  return call(request, api, 'POST', '/api/admin/setting-values', {
    data: { type: 'setting-values', attributes: { key, scope, value } },
  });
}

/** True for `putSetting`'s two successes: `200` (updated) and `201` (created). */
export function stored(result: ApiResult): boolean {
  return result.status === 200 || result.status === 201;
}

/** Removes the value of `key` stored at `scope` (`DELETE …/setting-values/{id}`, `204`); null when none was stored. */
export async function deleteSetting(
  request: APIRequestContext,
  api: ApiClient,
  key: string,
  scope: 'platform' | 'tenant',
): Promise<ApiResult | null> {
  const id = await settingValueId(request, api, key, scope);
  return id === null ? null : call(request, api, 'DELETE', `/api/admin/setting-values/${encodeURIComponent(id)}`);
}

/**
 * Before the gate, skips a case that reads or writes a kn-identity setting through core's
 * settings API while core does not know the setting's definition: core installs a module
 * package's definitions only after a kn-core follow-up (spec §9, items 2 and 3), and until then
 * it answers 404 for every `identity.*` key. At the gate the case runs, and fails if the key is
 * still unknown.
 */
export async function skipUnlessSettingDefined(request: APIRequestContext, api: ApiClient, key: string): Promise<void> {
  if (!BEFORE_GATE) {
    return;
  }
  const result = await call(request, api, 'GET', `/api/admin/settings/${key}`);
  test.skip(
    result.status === 404,
    `needs kn-core to install kn-identity's setting definitions (kn-dev spec p1/09a §9, item 2): ` +
      `GET /api/admin/settings/${key} answers 404`,
  );
}

/** The effective value of a setting (spec 04 read document). */
export async function getSetting(request: APIRequestContext, api: ApiClient, key: string): Promise<unknown> {
  const result = await call(request, api, 'GET', `/api/admin/settings/${key}`);
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const data = result.body.data;
  return isRecord(data) && isRecord(data.attributes) ? data.attributes.value : undefined;
}

// ---------------------------------------------------------------------------------------------
// Direct login (Kelta Next path: under the tenant issuer, spec C17)
// ---------------------------------------------------------------------------------------------

export async function directLogin(
  request: APIRequestContext,
  body: unknown,
  issuer = env.issuer,
): Promise<Fetched> {
  return fetched(
    await credentialRequest(reach(`${issuer}/auth/direct-login`, issuer), () => request.post(reach(`${issuer}/auth/direct-login`, issuer), {
      data: typeof body === 'string' ? body : JSON.stringify(body),
      headers: { 'Content-Type': 'application/json', Accept: 'application/json' },
      failOnStatusCode: false,
      maxRedirects: 0,
    }), "POST"),
  );
}

// ---------------------------------------------------------------------------------------------
// A real browser (review 2026-11-01, finding 5): Playwright's Chromium, which applies the CSP
// ---------------------------------------------------------------------------------------------

export interface RealBrowserRun<T> {
  readonly result: T;
  /** Every console message about the Content Security Policy, in order. */
  readonly cspReports: readonly string[];
}

/** Runs `use` in a new Chromium page and collects its CSP reports. Skips when AUTH_BASE_URL is set. */
export async function inChromium<T>(
  playwright: PlaywrightWorkerArgs['playwright'],
  use: (page: BrowserPage) => Promise<T>,
): Promise<RealBrowserRun<T>> {
  test.skip(optional('AUTH_BASE_URL') !== null, WAITS.realBrowser);
  const browser = await playwright.chromium.launch();
  try {
    const context = await browser.newContext({ ignoreHTTPSErrors: optional('AUTH_INSECURE_TLS') === '1' });
    const page = await context.newPage();
    const cspReports: string[] = [];
    page.on('console', (message) => {
      if (/content security policy|securitypolicyviolation/i.test(message.text())) {
        cspReports.push(message.text());
      }
    });
    await page.addInitScript(() => {
      document.addEventListener('securitypolicyviolation', (event) => {
        console.error(`securitypolicyviolation ${event.violatedDirective} ${event.blockedURI}`);
      });
    });
    const result = await use(page);
    return { result, cspReports };
  } finally {
    await browser.close();
  }
}

/**
 * Opens an authorization URL in a real browser, signs in through the form as a user does, and
 * returns the URL the browser was sent to on the client. Nothing listens there: the request is
 * caught, its failure ignored.
 */
export async function realBrowserSignIn(
  page: BrowserPage,
  url: string,
  redirectUri: string,
  credentials: Credentials,
): Promise<URL | null> {
  await page.goto(url);
  await page.locator('#username').fill(credentials.username);
  await page.locator('#password').fill(credentials.password);
  const callback = page.waitForRequest((r) => isRedirectTo(r.url(), redirectUri), { timeout: 15_000 });
  await page.locator('#submit').click();
  const request = await callback.catch(() => null);
  return request === null ? null : new URL(request.url());
}
