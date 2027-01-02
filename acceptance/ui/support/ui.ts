/**
 * P1.11 — shared environment, fixtures and helpers for the specs in ../tests
 * (spec: kn-dev/specs/p1/11-catalog-shell.md, reviewed 2026-11-01). Not a test file.
 *
 * Status (2026-11-01): not yet run. The stack has no kn-shell image yet (README.md).
 *
 * Every spec here is a Kelta Next suite (spec §6, Q5). UI routes, markup and test ids are not
 * external contract. The 35 gate cases are ports of kn-acceptance's retired reference suite
 * `ui/` with the same titles and flows (README.md lists every difference).
 *
 * Nothing install-specific is written in a test: the origin, the slug and the accounts come
 * from the environment (agent guide rule 0).
 *
 * Environment:
 *   UI_BASE_URL         required. The Kelta origin (the edge), no slug, no trailing slash.
 *   UI_TENANT_SLUG      required. The workspace the suite signs in to.
 *   UI_USERNAME         required. A System Administrator of that workspace who signs in
 *   UI_PASSWORD         through kn-identity's form with no second factor.
 *   UI_MEMBER_USERNAME  optional. A user of the same workspace whose profile holds API_ACCESS
 *   UI_MEMBER_PASSWORD  but lacks VIEW_SETUP, CUSTOMIZE_APPLICATION, MANAGE_USERS, VIEW_ALL_DATA
 *                       and MODIFY_ALL_DATA (spec R4, C24). Cases that need it skip.
 *   UI_NO_API_USERNAME  optional. A user of the same workspace without API_ACCESS (spec 06's
 *   UI_NO_API_PASSWORD  Minimum Access profile; spec 11 R4, boot step 6). Cases that need it skip.
 *   API_TOKEN           optional. An access token of the admin for data setup. Default: the
 *                       access token auth.setup.ts saved (see apiToken()).
 *   UI_SECURE_ORIGINS   optional. "1" when UI_BASE_URL is plain http on a host other than
 *                       localhost: full Chromium treats it as a secure context (PKCE needs
 *                       crypto.subtle, spec Boot step 2).
 *   KN_PHASE, KN_SLICES, SETTLE_MS
 *                       as in the other suites (../../api/support/tenancy.ts).
 */
import { withCollectionPrefix } from '../../support/wire';
import { readFileSync } from 'node:fs';
import { randomBytes } from 'node:crypto';
import { captureAuthSecrets, type AuthSecretCapture } from '../../identity/support/auth-secret-capture';
import { registerRunSecret } from '../../support/run-secrets.mjs';
import type { Browser, BrowserContext } from '@playwright/test';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess, awaitFixtureMetadata, type RecordAccess } from '../../support/owned-record-access';
import { sliceBuilt } from './slices';
import {
  expect,
  test as base,
  type APIRequestContext,
  type Locator,
  type Page,
} from '@playwright/test';

export function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

export const KN_PHASE = Number(optional('KN_PHASE') ?? '1');
export const SETTLE_MS = Number(optional('SETTLE_MS') ?? '2000');

export const UI_BASE_URL = (optional('UI_BASE_URL') ?? '').replace(/\/+$/, '');
export const SLUG = optional('UI_TENANT_SLUG') ?? '';

export interface Credentials {
  readonly username: string;
  readonly password: string;
}

export const ADMIN: Credentials = {
  username: optional('UI_USERNAME') ?? '',
  password: optional('UI_PASSWORD') ?? '',
};

function credentialsFrom(user: string, password: string): Credentials | null {
  const username = optional(user);
  const secret = optional(password);
  return username === null || secret === null ? null : { username, password: secret };
}

export const MEMBER = credentialsFrom('UI_MEMBER_USERNAME', 'UI_MEMBER_PASSWORD');

/** (review 2026-11-01, finding 10) A user without API_ACCESS: every `/api/me/*` call is 403. */
export const NO_API_USER = credentialsFrom('UI_NO_API_USERNAME', 'UI_NO_API_PASSWORD');

/** Where auth.setup.ts saves the signed-in browser state. */
export const STORAGE = {
  admin: '.auth/kn-ui-admin.json',
  member: '.auth/kn-ui-member.json',
} as const;

/** A browser state with nothing in it: the signed-out cases start here. */
export const SIGNED_OUT = { cookies: [], origins: [] };

// ---------------------------------------------------------------------------------------------
// What the stack has built (same rules as the other suites)
// ---------------------------------------------------------------------------------------------

function sliceId(value: string): string {
  const id = value.trim().toLowerCase();
  return /^\d[a-z]?$/.test(id) ? `0${id}` : id;
}

const KN_SLICES = optional('KN_SLICES');
const builtSlices: ReadonlySet<string> | null =
  KN_SLICES === null ? null : new Set(KN_SLICES.split(',').map(sliceId).filter((id) => id !== ''));

/** True when the stack has built every named Phase 1 slice. Unset KN_SLICES or KN_PHASE ≥ 2: all. */
export function slicesBuilt(...slices: string[]): boolean {
  if (KN_PHASE >= 2 || builtSlices === null) {
    return true;
  }
  return slices.every((slice) => builtSlices.has(sliceId(slice)));
}

export function runsWhen(...slices: string[]): string {
  const verb = slices.length === 1 ? 'lands' : 'land';
  return `runs when ${slices.join(' / ')} ${verb} (KN_SLICES=${KN_SLICES ?? ''})`;
}

/** The boot path every case needs (spec §6 "Gate cases"). */
export const BOOT_PATH = ['03', '04', '06', '08', '09a', '10', '11'] as const;

export const WAITS = {
  member: 'needs UI_MEMBER_USERNAME and UI_MEMBER_PASSWORD: an API_ACCESS user without the setup and user permissions',
  noApi: 'needs UI_NO_API_USERNAME and UI_NO_API_PASSWORD: a user without API_ACCESS',
  secondGroup: 'needs two setup groups; Phase 1 seeds one (spec ui-setup-categories)',
  splitTopology: "needs the issuer on its own origin (the gate's split topology, spec 11 A3)",
} as const;

/** Skips the whole file unless the boot path and `extra` slices are built. */
export function requireSlices(...extra: string[]): void {
  const all = [...BOOT_PATH, ...extra];
  test.skip(!slicesBuilt(...all), runsWhen(...all));
}

// ---------------------------------------------------------------------------------------------
// Pages
// ---------------------------------------------------------------------------------------------

/** `/<slug><path>`: every workspace page (spec R1). */
export function tenantPath(path: string): string {
  return `/${SLUG}${path}`;
}

/** A path regex under the workspace. */
export function tenantUrlPattern(path: string): RegExp {
  const escaped = `/${SLUG}${path}`.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  return new RegExp(escaped);
}

export function errorMessage(page: Page): Locator {
  return page.getByTestId('error-message');
}

/**
 * Waits for `content` or `error-message`. Fails fast with the error text, or with "stuck
 * loading" when only a busy indicator shows (spec R29).
 */
export async function waitForContentReady(page: Page, content: Locator, timeout = 15_000): Promise<void> {
  const error = errorMessage(page);
  try {
    await content.or(error).first().waitFor({ state: 'visible', timeout });
  } catch {
    const busy = await page.locator('[aria-busy="true"], [data-testid*="loading"]').first().isVisible().catch(() => false);
    throw new Error(busy ? 'stuck in a loading state: no content and no error' : `no content and no error in ${timeout} ms`);
  }
  if (await error.isVisible()) {
    throw new Error(`the page showed an error: ${(await error.textContent())?.trim() ?? ''}`);
  }
}

/** The open dialog or alert dialog (spec R30). */
export function dialog(page: Page): Locator {
  return page.getByRole('alertdialog').or(page.getByRole('dialog'));
}

export async function confirmDialog(page: Page, name: RegExp | string = /delete|confirm|yes/i): Promise<void> {
  await dialog(page).getByRole('button', { name }).click();
}

// ---------------------------------------------------------------------------------------------
// Sign-in through kn-identity's form (spec Q17; spec 09a: #username, #password, #submit)
// ---------------------------------------------------------------------------------------------

/**
 * From `/<slug>/login` to a signed-in page of the workspace. The login page normally starts
 * sign-in by itself (spec R6); after a sign-out in this tab it shows its button, which this
 * presses.
 */
export async function signInThroughForm(page: Page, who: Credentials): Promise<void> {
  await submitSignInForm(page, who);
  await waitUntilSignedIn(page);
}

/**
 * Opens kn-identity's form from `/<slug>/login` and submits it; does not wait for the app.
 * (review 2026-11-01, finding 10) The no-API user lands on the boot access-denied page, which
 * has no app chrome. The login page's own start counts as one automatic trip of this tab (spec
 * Loop guard); a click on its button is a manual trip and counts nothing.
 */
export async function submitSignInForm(page: Page, who: Credentials): Promise<void> {
  if (who.username === '' || who.password === '') {
    throw new Error('UI_USERNAME and UI_PASSWORD are required (see README.md)');
  }
  // kn-identity answers the form 503 while it is busy; the refused attempt changed nothing, so
  // sign-in starts again, as a person would, backing off 1, 2, then 4 s for five more tries (about
  // 15 s): kn-identity stayed busy for 8 s in gate 43122099218 (all-in-one). Any other answer goes on.
  for (let attempt = 1; ; attempt++) {
    // The login page's own start can meet the same busy 503 at the authorize endpoint (gate
    // 42808228438, split: a database stall); the browser then stays on that answer, so sign-in
    // starts again too.
    const busy = page
      .waitForResponse(
        (reply) =>
          reply.request().isNavigationRequest() &&
          reply.status() === 503 &&
          new URL(reply.url()).pathname.endsWith('/oauth2/authorize'),
        { timeout: 45_000 },
      )
      .then(
        () => 'busy' as const,
        () => new Promise<never>(() => undefined),
      );
    await page.goto(tenantPath('/login'), { waitUntil: 'load' });
    const username = page.locator('#username');
    const button = page.getByTestId('login-page').locator('button[type="button"]').first();
    const shown = username
      .or(button)
      .first()
      .waitFor({ state: 'visible', timeout: 45_000 })
      .then(() => 'shown' as const);
    if ((await Promise.race([shown, busy])) === 'busy' && attempt < 6) {
      shown.catch(() => undefined);
      await new Promise((resolve) => setTimeout(resolve, Math.min(1000 * 2 ** (attempt - 1), 4000)));
      continue;
    }
    await shown;
    if (!(await username.isVisible())) {
      await button.click();
    }
    await username.waitFor({ state: 'visible', timeout: 45_000 });
    await username.fill(who.username);
    await page.locator('#password').fill(who.password);
    const answered = page.waitForResponse(
      (reply) => reply.request().method() === 'POST' && new URL(reply.url()).pathname.endsWith('/login'),
      { timeout: 60_000 },
    );
    await page.locator('#submit').click();
    if ((await answered).status() !== 503 || attempt === 6) break;
    await new Promise((resolve) => setTimeout(resolve, Math.min(1000 * 2 ** (attempt - 1), 4000)));
  }
}

/** On a workspace page that is neither the login page nor the callback, with the user menu. */
export async function waitUntilSignedIn(page: Page): Promise<void> {
  await page.waitForURL(
    (url) =>
      url.pathname.startsWith(`/${SLUG}/`) && !url.pathname.includes('/auth/callback') && !url.pathname.endsWith('/login'),
    { timeout: 60_000 },
  );
  await expect(page.getByTestId('user-menu-button')).toBeVisible({ timeout: 30_000 });
}

/** Signs out through the user menu. */
export async function signOut(page: Page): Promise<void> {
  const appOrigin = new URL(page.url()).origin;
  await page.getByTestId('user-menu-button').click();
  await page.getByTestId('user-menu-sign-out').click();
  // Through the end-session endpoint (or straight to the post-logout URI, without one) back
  // to the workspace's login page with logged_out=true (spec R12).
  await page.waitForURL(
    (url) => url.origin === appOrigin && url.pathname === `/${SLUG}/login` && url.searchParams.get('logged_out') === 'true',
    { timeout: 30_000 },
  );
}

// ---------------------------------------------------------------------------------------------
// The tenant issuer (spec 11 Sign-in; spec 09a discovery)
// ---------------------------------------------------------------------------------------------

export interface Issuer {
  /** `{issuerBase}/{slug}`. */
  readonly issuer: string;
  /** (review 2026-11-01, finding 1) The issuer base's origin: the app origin, or its own. */
  readonly origin: string;
  readonly discovery: string;
  readonly authorize: string;
  readonly token: string;
  /** Discovery's `end_session_endpoint` (spec 09b), or null before 09b. */
  readonly endSession: string | null;
  readonly clientId: string;
}

/** The tenant issuer and its endpoints, from config.json and discovery. */
export async function issuerOf(request: APIRequestContext): Promise<Issuer> {
  const config = (await (await request.get(`${UI_BASE_URL}/ui/shell/config.json`)).json()) as unknown;
  if (!isRecord(config) || typeof config.issuerBase !== 'string' || typeof config.clientId !== 'string') {
    throw new Error('config.json has no issuerBase or clientId');
  }
  const issuer = `${config.issuerBase}/${SLUG}`;
  const discovery = `${issuer}/.well-known/openid-configuration`;
  const metadata = (await (await request.get(discovery)).json()) as unknown;
  if (
    !isRecord(metadata) ||
    typeof metadata.authorization_endpoint !== 'string' ||
    typeof metadata.token_endpoint !== 'string'
  ) {
    throw new Error(`no authorization_endpoint or token_endpoint at ${issuer}`);
  }
  return {
    issuer,
    origin: new URL(config.issuerBase).origin,
    discovery,
    authorize: metadata.authorization_endpoint,
    token: metadata.token_endpoint,
    endSession: typeof metadata.end_session_endpoint === 'string' ? metadata.end_session_endpoint : null,
    clientId: config.clientId,
  };
}

/** Counts this page's top-level navigations to the authorization endpoint (spec Terms: trip). */
export function countAuthorizeTrips(page: Page, authorize: string): () => number {
  let trips = 0;
  page.on('request', (req) => {
    if (req.isNavigationRequest() && req.frame() === page.mainFrame() && req.url().startsWith(authorize)) {
      trips += 1;
    }
  });
  return () => trips;
}

/** Counts this page's `POST`s to the token endpoint, optionally of one grant type. */
export function countTokenRequests(page: Page, token: string, grant?: string): () => number {
  let count = 0;
  page.on('request', (req) => {
    const sameEndpoint = req.method() === 'POST' && req.url().split('?')[0] === token;
    if (sameEndpoint && (grant === undefined || (req.postData() ?? '').includes(`grant_type=${grant}`))) {
      count += 1;
    }
  });
  return () => count;
}

/**
 * Headers for a faked issuer answer (`route.fulfill`). With the issuer on its own origin the
 * call is cross-origin with credentials, so the browser reads the answer only with these.
 */
export function issuerCorsHeaders(): Record<string, string> {
  return { 'Access-Control-Allow-Origin': new URL(UI_BASE_URL).origin, 'Access-Control-Allow-Credentials': 'true' };
}

/** The browser keys of the shell that name this workspace (spec Sign-in, Sign-out, Home). */
export const KEYS = {
  session: `kelta_auth_tokens:${SLUG}`,
  legacyRecentRecords: `kelta:recent-records:${SLUG}`, // Removed by p8/27 R8.
  loggedOut: `kelta_auth_just_logged_out:${SLUG}`,
  loginAttempts: `kelta_auth_login_attempts:${SLUG}`,
  recentWorkspaces: 'kelta_recent_tenants',
} as const;

/**
 * (review 2026-11-01, finding 2) The refresh cookie's name for an issuer (spec 11 Refresh, X16;
 * spec 09b Refresh cookie): `__Secure-kn_rt` on https, `kn_rt` (without `Secure`) on an http
 * loopback issuer such as the gate's.
 */
export function refreshCookieName(issuer: string): string {
  return new URL(issuer).protocol === 'https:' ? '__Secure-kn_rt' : 'kn_rt';
}

// ---------------------------------------------------------------------------------------------
// Data setup through the API (spec 07, spec 08)
// ---------------------------------------------------------------------------------------------

interface SavedState {
  readonly origins?: ReadonlyArray<{ readonly origin: string; readonly localStorage: ReadonlyArray<{ name: string; value: string }> }>;
}

let cachedToken: string | null = null;

/**
 * The admin's access token for data setup: API_TOKEN, else the one auth.setup.ts saved. This is
 * the only place the suite reads the shell's session storage (spec Sign-in: the format is
 * internal), and it only reads.
 */
export function apiToken(): string {
  if (cachedToken !== null) {
    return cachedToken;
  }
  const fromEnv = optional('API_TOKEN');
  if (fromEnv !== null) {
    registerRunSecret(fromEnv);
    cachedToken = fromEnv;
    return fromEnv;
  }
  const state = JSON.parse(readFileSync(STORAGE.admin, 'utf8')) as SavedState;
  for (const origin of state.origins ?? []) {
    const entry = origin.localStorage.find((item) => item.name === KEYS.session);
    if (entry !== undefined) {
      const token = (JSON.parse(entry.value) as { accessToken?: unknown }).accessToken;
      if (typeof token === 'string' && token !== '') {
        registerRunSecret(token);
        cachedToken = token;
        return token;
      }
    }
  }
  throw new Error(`no session for ${SLUG} in ${STORAGE.admin}; run the setup project or set API_TOKEN`);
}

/**
 * The member's access token, from the session the member setup saved (needs MEMBER): for a case
 * that must read as a user without VIEW_ALL_DATA. Only reads, as `apiToken` does.
 */
export function memberToken(): string {
  const state = JSON.parse(readFileSync(STORAGE.member, 'utf8')) as SavedState;
  for (const origin of state.origins ?? []) {
    const entry = origin.localStorage.find((item) => item.name === KEYS.session);
    if (entry !== undefined) {
      const token = (JSON.parse(entry.value) as { accessToken?: unknown }).accessToken;
      if (typeof token === 'string' && token !== '') {
        registerRunSecret(token);
        return token;
      }
    }
  }
  throw new Error(`no session for ${SLUG} in ${STORAGE.member}; run the member setup project`);
}

export interface Reply {
  readonly status: number;
  readonly headers: Record<string, string>;
  readonly body: Record<string, unknown>;
  readonly text: string;
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/**
 * One call of the tenant's API as the signed-in admin. A `503` is the platform saying the attempt
 * rolled back while a replica converges after a metadata change (or the tenant is at its
 * concurrency limit), and to retry: it is retried here for up to SETTLE_MS × 10, then returned.
 */
export async function api(
  request: APIRequestContext,
  method: 'GET' | 'POST' | 'PATCH' | 'DELETE',
  path: string,
  body?: unknown,
  headers: Record<string, string> = {},
): Promise<Reply> {
  const deadline = Date.now() + SETTLE_MS * 10;
  let reply = await apiOnce(request, method, path, body, headers);
  while (reply.status === 503 && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 250));
    reply = await apiOnce(request, method, path, body, headers);
  }
  return reply;
}

async function apiOnce(
  request: APIRequestContext,
  method: 'GET' | 'POST' | 'PATCH' | 'DELETE',
  path: string,
  body: unknown,
  headers: Record<string, string>,
): Promise<Reply> {
  if (UI_BASE_URL === '' || SLUG === '') {
    throw new Error('UI_BASE_URL and UI_TENANT_SLUG are required (see README.md)');
  }
  const response = await request.fetch(`${UI_BASE_URL}/${SLUG}${path}`, {
    method,
    headers: {
      Accept: 'application/vnd.api+json',
      Authorization: `Bearer ${apiToken()}`,
      ...(body === undefined ? {} : { 'Content-Type': 'application/vnd.api+json' }),
      ...headers,
    },
    data: body === undefined ? undefined : JSON.stringify(body),
    failOnStatusCode: false,
  });
  const text = await response.text();
  let parsed: unknown = {};
  try {
    parsed = text === '' ? {} : JSON.parse(text);
  } catch {
    parsed = {};
  }
  return { status: response.status(), headers: response.headers(), body: isRecord(parsed) ? parsed : {}, text };
}

function dataOf(reply: Reply): Record<string, unknown> {
  const data = reply.body.data;
  if (!isRecord(data)) {
    throw new Error(`no data in ${reply.status}: ${reply.text.slice(0, 300)}`);
  }
  return data;
}

/** Polls `check` until true, up to SETTLE_MS × 10. */
export async function eventually(what: string, check: () => Promise<boolean>): Promise<void> {
  const deadline = Date.now() + SETTLE_MS * 10;
  for (;;) {
    if (await check()) {
      return;
    }
    if (Date.now() > deadline) {
      throw new Error(`timed out waiting for ${what}`);
    }
    await new Promise((resolve) => setTimeout(resolve, 200));
  }
}

/** A collection name no other run uses: `acc_p111_<prefix>_<hex>`. */
export function uniqueName(prefix: string): string {
  return `acc_p111_${prefix}_${randomBytes(4).toString('hex')}`;
}

/** An email no other run uses, under the reserved `.invalid` TLD (RFC 2606). */
export function uniqueEmail(prefix: string): string {
  return `acc-p111-${prefix}-${randomBytes(4).toString('hex')}@example.invalid`;
}

export interface FieldInput {
  readonly name: string;
  readonly displayName?: string;
  readonly type: string;
  readonly required?: boolean;
  /** Approved15 field configuration, sent unchanged to the ordinary definition API. */
  readonly picklist?: Record<string, unknown>;
  /** p2/16: prospective computed definition, carried by the common collection-definitions body. */
  readonly formula?: { readonly expression: string; readonly returnType: 'TEXT' | 'NUMBER' | 'BOOLEAN' };
  /** LOOKUP and MASTER_DETAIL: the target collection's name (sent as `reference.collection`). */
  readonly referenceTarget?: string;
  /** p2/42: a self LOOKUP the tree operators walk. */
  readonly hierarchical?: boolean;
  /** p8/13: a BOOLEAN formula over the record; the field applies only while it is true. */
  readonly applicableWhen?: string;
  /** p8/14: how the value shows (`field-display.v1`: format, icon, valueIcon, rules, align). */
  readonly display?: Record<string, unknown>;
  /** p8/16: the field's derivation (`derive.v1`: expression, lookups, editable). */
  readonly derive?: Record<string, unknown>;
}

export interface Collection {
  readonly id: string;
  readonly name: string;
  readonly displayName: string;
}

export interface DefineInput {
  readonly name?: string;
  readonly displayName?: string;
  readonly active?: boolean;
  readonly displayField?: string;
  /** p8/14: a name of the icon set, drawn wherever the collection or its records are named. */
  readonly icon?: string;
  readonly fields?: readonly FieldInput[];
}

/** Data the tests make, removed after each test. */
export class DataFactory {
  private readonly collections: string[] = [];
  private readonly userEmails: string[] = [];
  private readonly recordAccessGrants: string[] = [];
  private readonly globalPicklists: string[] = [];

  constructor(private readonly request: APIRequestContext) {}

  /**
   * One `POST /api/collection-definitions` call (spec 07 C20, spec p2/40 → Non-resource endpoints). (review 2026-11-01, finding 13) An active collection: waits
   * until its record route answers. An inactive one answers 404 on every record route (spec 07
   * R22, spec 08 R2): waits until the collection itself reads back inactive.
   */
  async defineCollection(
    input: DefineInput = {},
    options: { readonly deferRecordRouteUntilAuthorized?: boolean; readonly recordAccess?: RecordAccess } = {},
  ): Promise<Collection> {
    const name = input.name ?? uniqueName('c');
    const displayName = input.displayName ?? `Acc ${name}`;
    // A definition names a reference target as `reference: {collection}` (spec 07 → `_define`);
    // `referenceTarget` is the `/api/fields` attribute (R18), refused here as a tenant key.
    const fields = (input.fields ?? []).map(({ referenceTarget, ...field }) => ({
      displayName: field.name,
      ...field,
      ...(referenceTarget === undefined ? {} : { reference: { collection: referenceTarget } }),
    }));
    const reply = await withCollectionPrefix(name, (idPrefix) => api(this.request, 'POST', '/api/collection-definitions', {
      data: {
        type: 'collection-definitions',
        attributes: {
          name,
          idPrefix,
          displayName,
          active: input.active ?? true,
          ...(input.displayField === undefined ? {} : { displayField: input.displayField }),
          ...(input.icon === undefined ? {} : { icon: input.icon }),
          fields,
        },
      },
    }));
    expect(reply.status, `define ${name}: ${reply.text.slice(0, 300)}`).toBe(201);
    // The definition's id is the name; the collection's id is its `collection` relationship.
    const relationships = dataOf(reply).relationships;
    const collection = isRecord(relationships) && isRecord(relationships.collection) ? relationships.collection.data : undefined;
    const id = String(isRecord(collection) ? collection.id : '');
    this.collections.push(id);
    const grant = await grantOwnedRecordAccess((method, path, body) => api(this.request, method, path, body), eventually, sliceBuilt('p2/14'), {id,name}, options.recordAccess);
    if (grant !== undefined) this.recordAccessGrants.push(grant);
    if (input.active === false) {
      await eventually(`inactive collection ${name}`, async () => {
        const reply = await api(this.request, 'GET', `/api/collections/${id}`);
        const data = reply.body.data;
        return reply.status === 200 && isRecord(data) && isRecord(data.attributes) && data.attributes.active === false;
      });
    } else if (!(sliceBuilt('p2/14') && options.deferRecordRouteUntilAuthorized)) {
      await this.waitForRecordRoute(name);
    } else {
      await eventually(`definition metadata ${name}`, async () => (await api(this.request, 'GET', `/api/collections/${id}`)).status === 200);
    }
    //14 callers may need to create an object grant first. Such tests must explicitly
    // await real admitted record access after the grant; this is not a skipped test.
    return { id, name, displayName };
  }

  /** A collection with a required STRING `title` as its display field (the record suites). */
  async titledCollection(recordAccess?: RecordAccess): Promise<Collection> {
    return this.defineCollection({
      displayField: 'title',
      fields: [{ name: 'title', displayName: 'Title', type: 'STRING', required: true }],
    }, {recordAccess});
  }

  /** Registers a collection the UI created, so it is removed after the test. */
  async track(name: string): Promise<void> {
    const reply = await api(this.request, 'GET', `/api/collections?filter[name][eq]=${encodeURIComponent(name)}`);
    const rows = reply.body.data;
    if (Array.isArray(rows)) {
      for (const row of rows) {
        if (isRecord(row)) {
          this.collections.push(String(row.id));
        }
      }
    }
  }

  /** A global picklist this test created; remove only after its owned collections. */
  trackGlobalPicklist(id: string): void { this.globalPicklists.push(id); }

  /** A user the UI creates, by email: set INACTIVE after the test (users are never deleted, spec 06 C12). */
  trackUser(email: string): void {
    this.userEmails.push(email);
  }

  async addField(collection: Collection, field: FieldInput): Promise<string> {
    const { type, ...rest } = field;
    const reply = await api(this.request, 'POST', '/api/fields', {
      // `type` is the attribute `fieldType` and `collectionId` a relationship (spec p2/40 D6, A4).
      data: {
        type: 'fields',
        attributes: { displayName: field.name, ...rest, fieldType: type },
        relationships: { collectionId: { data: { type: 'collections', id: collection.id } } },
      },
    });
    expect(reply.status, `field ${field.name}: ${reply.text.slice(0, 300)}`).toBe(201);
    return String(dataOf(reply).id);
  }

  async createRecord(collection: Collection, attributes: Record<string, unknown>): Promise<string> {
    const reply = await api(this.request, 'POST', `/api/${collection.name}`, {
      data: { type: collection.name, attributes },
    });
    expect(reply.status, `record in ${collection.name}: ${reply.text.slice(0, 300)}`).toBe(201);
    return String(dataOf(reply).id);
  }

  async patchRecord(collection: Collection, id: string, attributes: Record<string, unknown>): Promise<void> {
    const reply = await api(this.request, 'PATCH', `/api/${collection.name}/${id}`, {
      data: { type: collection.name, id, attributes },
    });
    expect(reply.status, `patch ${collection.name}/${id}: ${reply.text.slice(0, 300)}`).toBe(200);
  }

  async waitForRecordRoute(name: string): Promise<void> {
    await eventually(`record route /api/${name}`, async () => {
      return (await api(this.request, 'GET', `/api/${name}?page[size]=1`)).status === 200;
    });
  }

  /** Force-deletes every collection this test made (any status: cleanup); deactivates its users. */
  async cleanUp(): Promise<void> {
    const grantFailures: unknown[] = [];
    for (const id of this.recordAccessGrants.splice(0).reverse()) {
      try { await releaseOwnedRecordAccess((method, path, body) => api(this.request, method, path, body), eventually, id); }
      catch (failure) { grantFailures.push(failure); }
    }
    for (const id of this.collections.splice(0).reverse()) {
      if (sliceBuilt('p2/14')) await awaitFixtureMetadata((method, path, body) => api(this.request, method, path, body), eventually);
      const removed = await api(this.request, 'DELETE', `/api/collections/${id}?confirmDestructive=true`);
      if (sliceBuilt('p2/14')) expect([204, 404], 'owned collection cleanup').toContain(removed.status);
    }
    for (const id of this.globalPicklists.splice(0).reverse()) {
      if (sliceBuilt('p2/14')) await awaitFixtureMetadata((method, path, body) => api(this.request, method, path, body), eventually);
      const deleted = await api(this.request, 'DELETE', `/api/global-picklists/${id}`);
      expect(deleted.status, 'owned global picklist cleanup').toBe(204);
    }
    for (const email of this.userEmails.splice(0)) {
      const found = await api(this.request, 'GET', `/api/users?filter[email][eq]=${encodeURIComponent(email)}`);
      for (const row of Array.isArray(found.body.data) ? found.body.data.filter(isRecord) : []) {
        await api(this.request, 'PATCH', `/api/users/${String(row.id)}`, {
          data: { type: 'users', id: String(row.id), attributes: { status: 'INACTIVE' } },
        });
      }
    }
    if (grantFailures.length > 0) throw new AggregateError(grantFailures, 'owned fixture grant cleanup failed');
  }
}

const authCaptures = new Set<AuthSecretCapture>();
/** Manual contexts need the same capture as the automatic page fixture. */
export async function newCapturedContext(browser: Browser, options: Parameters<Browser['newContext']>[0] = {}): Promise<BrowserContext> {
  const context = await browser.newContext(options);
  authCaptures.add(await captureAuthSecrets(context));
  return context;
}

/** `test` with the signed-in admin's data factory, cleaned up after each test. */
export const test = base.extend<{ data: DataFactory; _authSecrets: void }>({
  _authSecrets: [async ({ context }, use) => {
    authCaptures.add(await captureAuthSecrets(context));
    try { await use(); } finally {
      const results = await Promise.allSettled([...authCaptures].map(capture => capture.finish()));
      authCaptures.clear();
      const rejected = results.flatMap(result => (result.status === 'rejected' ? [result.reason as { reasons?: string[] }] : []));
      if (rejected.length > 0) {
        const reasons = [...new Set(rejected.flatMap(failure => failure.reasons ?? ['unknown']))];
        throw new Error(`authentication secret capture incomplete (${reasons.join(', ')})`);
      }
    }
  }, { auto: true }],
  data: async ({ request }, use) => {
    const factory = new DataFactory(request);
    await use(factory);
    await factory.cleanUp();
  },
});

export { expect };
