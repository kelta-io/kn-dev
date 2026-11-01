/**
 * P1.11 — shared environment, fixtures and helpers for the drafts in this folder
 * (spec: kn-dev/specs/p1/11-catalog-shell.md, draft 2026-11-01). Not a test file.
 *
 * Status: not yet run.
 *
 * Every draft here is a Kelta Next suite (spec §6, Q5). UI routes, markup and test ids are not
 * external contract, so no case is `@contract`; the 35 gate cases are ports of kn-acceptance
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
 *   UI_MEMBER_USERNAME  optional. A user of the same workspace whose profile lacks VIEW_SETUP,
 *   UI_MEMBER_PASSWORD  CUSTOMIZE_APPLICATION and MANAGE_USERS (spec R4). Cases that need it skip.
 *   API_TOKEN           optional. An access token of the admin for data setup. Default: the
 *                       access token auth.setup.ts saved (see apiToken()).
 *   UI_SECURE_ORIGINS   optional. "1" when UI_BASE_URL is plain http on a host other than
 *                       localhost: full Chromium treats it as a secure context (PKCE needs
 *                       crypto.subtle, spec Boot step 2).
 *   KN_PHASE, KN_SLICES, SETTLE_MS
 *                       as in the P1.06 drafts.
 */
import { readFileSync } from 'node:fs';
import { randomBytes } from 'node:crypto';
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

const memberUsername = optional('UI_MEMBER_USERNAME');
const memberPassword = optional('UI_MEMBER_PASSWORD');
export const MEMBER: Credentials | null =
  memberUsername === null || memberPassword === null ? null : { username: memberUsername, password: memberPassword };

/** Where auth.setup.ts saves the signed-in browser state. */
export const STORAGE = {
  admin: '.auth/kn-ui-admin.json',
  member: '.auth/kn-ui-member.json',
} as const;

/** A browser state with nothing in it: the signed-out cases start here. */
export const SIGNED_OUT = { cookies: [], origins: [] };

// ---------------------------------------------------------------------------------------------
// What the stack has built (same rules as the P1.06 drafts)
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
  member: 'needs UI_MEMBER_USERNAME and UI_MEMBER_PASSWORD: a user without VIEW_SETUP, CUSTOMIZE_APPLICATION and MANAGE_USERS',
  secondGroup: 'needs two setup groups; Phase 1 seeds one (spec ui-setup-categories)',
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
  if (who.username === '' || who.password === '') {
    throw new Error('UI_USERNAME and UI_PASSWORD are required (see README.md)');
  }
  await page.goto(tenantPath('/login'), { waitUntil: 'load' });
  const username = page.locator('#username');
  const button = page.getByTestId('login-page').locator('button[type="button"]').first();
  await username.or(button).first().waitFor({ state: 'visible', timeout: 45_000 });
  if (!(await username.isVisible())) {
    await button.click();
  }
  await username.waitFor({ state: 'visible', timeout: 45_000 });
  await username.fill(who.username);
  await page.locator('#password').fill(who.password);
  await page.locator('#submit').click();
  await waitUntilSignedIn(page);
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
    cachedToken = fromEnv;
    return fromEnv;
  }
  const state = JSON.parse(readFileSync(STORAGE.admin, 'utf8')) as SavedState;
  for (const origin of state.origins ?? []) {
    const entry = origin.localStorage.find((item) => item.name === `kelta_auth_tokens:${SLUG}`);
    if (entry !== undefined) {
      const token = (JSON.parse(entry.value) as { accessToken?: unknown }).accessToken;
      if (typeof token === 'string' && token !== '') {
        cachedToken = token;
        return token;
      }
    }
  }
  throw new Error(`no session for ${SLUG} in ${STORAGE.admin}; run the setup project or set API_TOKEN`);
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

export async function api(
  request: APIRequestContext,
  method: 'GET' | 'POST' | 'PATCH' | 'DELETE',
  path: string,
  body?: unknown,
  headers: Record<string, string> = {},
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

export interface FieldInput {
  readonly name: string;
  readonly displayName?: string;
  readonly type: string;
  readonly required?: boolean;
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
  readonly fields?: readonly FieldInput[];
}

/** Data the tests make, removed after each test. */
export class DataFactory {
  private readonly collections: string[] = [];

  constructor(private readonly request: APIRequestContext) {}

  /** One `_define` call (spec 07 C20); waits until the record route answers. */
  async defineCollection(input: DefineInput = {}): Promise<Collection> {
    const name = input.name ?? uniqueName('c');
    const displayName = input.displayName ?? `Acc ${name}`;
    const fields = (input.fields ?? []).map((field) => ({ displayName: field.name, ...field }));
    const reply = await api(this.request, 'POST', '/api/collections/_define', {
      data: {
        type: 'collection-definitions',
        attributes: {
          name,
          displayName,
          active: input.active ?? true,
          ...(input.displayField === undefined ? {} : { displayField: input.displayField }),
          fields,
        },
      },
    });
    expect(reply.status, `define ${name}: ${reply.text.slice(0, 300)}`).toBe(201);
    const id = String(dataOf(reply).id);
    this.collections.push(id);
    await this.waitForRecordRoute(name);
    return { id, name, displayName };
  }

  /** A collection with a required STRING `title` as its display field (the record suites). */
  async titledCollection(): Promise<Collection> {
    return this.defineCollection({
      displayField: 'title',
      fields: [{ name: 'title', displayName: 'Title', type: 'STRING', required: true }],
    });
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

  async addField(collection: Collection, field: FieldInput): Promise<string> {
    const reply = await api(this.request, 'POST', '/api/fields', {
      data: { type: 'fields', attributes: { collectionId: collection.id, displayName: field.name, ...field } },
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

  /** Force-deletes every collection this test made (any status: cleanup). */
  async cleanUp(): Promise<void> {
    for (const id of this.collections.splice(0).reverse()) {
      await api(this.request, 'DELETE', `/api/collections/${id}?force=true`);
    }
  }
}

/** `test` with the signed-in admin's data factory, cleaned up after each test. */
export const test = base.extend<{ data: DataFactory }>({
  data: async ({ request }, use) => {
    const factory = new DataFactory(request);
    await use(factory);
    await factory.cleanUp();
  },
});

export { expect };
