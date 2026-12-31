/**
 * P9.08 — node settings and branding: shared helpers for ../tests/node-settings.spec.ts and
 * branding.spec.ts (spec: kn-dev/specs/p9/08-node-settings-and-branding.md). Not a test file.
 *
 * Kelta Next only. Every case is `forSlice('p9/08')`. Node values are `setting-values` rows with
 * scope `org-node` and the relationship `orgNodeId` (spec R3), written through
 * `/api/admin/setting-values` by tenant A's admin, which is bound at the root (spec R6). Every
 * helper that writes something returns what the case must delete; the cases delete it in
 * `finally`, values before the nodes they name.
 */
import { expect, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';

import {
  admin,
  call,
  expectStatus,
  isRecord,
  resourceOf,
  resourcesOf,
  until,
  type ApiResult,
  type Client,
  type Resource,
} from './org-tree';
import { Browser, choose, claimId, claimsOf, oidcClient, pickerOf, redeem, signIn, type OidcClient, type Person } from './sign-in';

export const ORG_NODE_SCOPE = 'org-node';
export const BRAND_NAME = 'ui.brand.name';
export const HOME_ROUTE = 'ui.home.route';
export const MESSAGE_SET = 'ui.messages.set';
export const THEME = 'ui.theme.active';
/** The built-in administrator profile, for the root-only write case (spec R6). */
export const ADMIN_PROFILE = 'System Administrator';
/** A client setting without the `org-node` scope (profile and user only, spec p2/23). */
export const NOT_A_NODE_KEY = 'ui.theme.mode';

/** Two seeded `ui-routes` names without path parameters (kn-core `metadata/system/records/ui-routes.json`; spec R12). */
export const HOME = 'core.app.home';
export const SEARCH = 'core.app.search';

export function nodeValueDocument(key: string, nodeId: string | null, value: unknown, scope = ORG_NODE_SCOPE): unknown {
  return {
    data: {
      type: 'setting-values',
      attributes: { key, scope, value },
      relationships: nodeId === null ? {} : { orgNodeId: { data: { type: 'org-nodes', id: nodeId } } },
    },
  };
}

/** `POST /api/admin/setting-values` of one node value: the raw answer. */
export function postNodeValue(
  request: APIRequestContext,
  client: Client,
  key: string,
  nodeId: string | null,
  value: unknown,
  scope = ORG_NODE_SCOPE,
): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/admin/setting-values', nodeValueDocument(key, nodeId, value, scope));
}

/** Writes a node value as the admin; asserts 201 and returns the row's id. */
export async function setNodeValue(request: APIRequestContext, key: string, nodeId: string, value: unknown): Promise<string> {
  const result = await postNodeValue(request, admin, key, nodeId, value);
  expect(result.status, `${key} at ${nodeId}: ${JSON.stringify(result.body)}`).toBe(201);
  return resourceOf(result).id;
}

/** Deletes setting values by id. A value already gone is fine. */
export async function dropValues(request: APIRequestContext, ids: readonly string[]): Promise<void> {
  for (const id of ids) {
    const result = await call(request, admin, 'DELETE', `/api/admin/setting-values/${encodeURIComponent(id)}`);
    expect([204, 404], `clean up setting value ${id}: ${JSON.stringify(result.body)}`).toContain(result.status);
  }
}

/** The admin's node values at one node (`filter[orgNodeId]`, spec R5). */
export async function valuesAt(request: APIRequestContext, nodeId: string): Promise<Resource[]> {
  const result = await call(request, admin, 'GET', `/api/admin/setting-values?filter[orgNodeId]=${encodeURIComponent(nodeId)}`);
  expectStatus(result, 200);
  return resourcesOf(result);
}

export interface Effective {
  readonly value: unknown;
  readonly source: Record<string, unknown>;
  readonly chain: ReadonlyArray<Record<string, unknown>>;
}

/** `GET /api/admin/settings/{key}` previewed at a node (and a profile): the raw answer. */
export function previewAt(request: APIRequestContext, client: Client, key: string, nodeId: string, profileId?: string): Promise<ApiResult> {
  const query = new URLSearchParams({ orgNodeId: nodeId });
  if (profileId !== undefined) {
    query.set('profileId', profileId);
  }
  return call(request, client, 'GET', `/api/admin/settings/${encodeURIComponent(key)}?${query.toString()}`);
}

function effectiveOf(result: ApiResult): Effective {
  const attributes = resourceOf(result).attributes;
  return {
    value: attributes.value,
    source: isRecord(attributes.source) ? attributes.source : {},
    chain: Array.isArray(attributes.chain) ? attributes.chain.filter(isRecord) : [],
  };
}

/** The effective value at a node, read until `accept` holds or SETTLE_MS passes. */
export async function effectiveAt(
  request: APIRequestContext,
  key: string,
  nodeId: string,
  accept: (effective: Effective) => boolean,
  profileId?: string,
): Promise<Effective> {
  return until(
    async () => {
      const result = await previewAt(request, admin, key, nodeId, profileId);
      expectStatus(result, 200);
      return effectiveOf(result);
    },
    accept,
  );
}

/** Whether the effective value came from the node value at `nodeId`. */
export function fromNode(effective: Effective, nodeId: string): boolean {
  return effective.source.scope === ORG_NODE_SCOPE && effective.source.scopeId === nodeId;
}

/** Creates a profile the case owns (`POST /api/profiles`, a name alone); returns its id. */
export async function createProfile(request: APIRequestContext, name: string): Promise<string> {
  const result = await call(request, admin, 'POST', '/api/profiles', { data: { type: 'profiles', attributes: { name } } });
  expect(result.status, `profile ${name}: ${JSON.stringify(result.body)}`).toBe(201);
  return resourceOf(result).id;
}

export async function dropProfile(request: APIRequestContext, id: string): Promise<void> {
  const result = await call(request, admin, 'DELETE', `/api/profiles/${encodeURIComponent(id)}`);
  expect([204, 404], `clean up profile ${id}: ${JSON.stringify(result.body)}`).toContain(result.status);
}

// ---------------------------------------------------------------------------------------------
// Themes and message sets (spec R11, R14; spec p2/23 → The config type `ui-themes`).
// ---------------------------------------------------------------------------------------------

/** A complete map that passes every contrast pair (as acceptance/ui-runtime's themes cases). */
const LIGHT: Record<string, string> = {
  bg: '#ffffff', surface: '#ffffff', muted: '#f1f1f1', accent: '#ececec', fg: '#111111', 'muted-fg': '#444444', border: '#777777',
  'input-border': '#777777', primary: '#1a4d8f', 'primary-hover': '#163f75', 'primary-fg': '#ffffff', danger: '#a11212',
  'danger-fg': '#ffffff', success: '#1b6e2c', warning: '#7a4b00', ring: '#1a4d8f',
};
const DARK: Record<string, string> = {
  ...LIGHT, bg: '#111111', surface: '#1b1b1b', muted: '#262626', accent: '#2c2c2c', fg: '#f5f5f5', 'muted-fg': '#c4c4c4', border: '#8a8a8a',
  'input-border': '#8a8a8a', primary: '#9cc3f5', 'primary-hover': '#b6d3f8', 'primary-fg': '#111111', danger: '#f5a3a3',
  'danger-fg': '#111111', success: '#9bdcaa', warning: '#f2c777', ring: '#9cc3f5',
};

/** A light `primary` that keeps every contrast pair with `primary-fg` white (spec p2/23's editor case). */
export const NODE_PRIMARY = '#0f3d7a';

/** Creates a `ui-themes` row whose light `primary` is `primary`, in `light` default mode; returns its id. */
export async function createTheme(request: APIRequestContext, name: string, primary: string): Promise<string> {
  const result = await call(request, admin, 'POST', '/api/ui-themes', {
    data: {
      type: 'ui-themes',
      attributes: { name, displayName: `Acceptance ${name}`, defaultMode: 'light', tokens: { light: { ...LIGHT, primary, ring: primary }, dark: DARK } },
    },
  });
  expect(result.status, `theme ${name}: ${JSON.stringify(result.body)}`).toBe(201);
  return resourceOf(result).id;
}

export async function dropTheme(request: APIRequestContext, id: string): Promise<void> {
  const result = await call(request, admin, 'DELETE', `/api/ui-themes/${encodeURIComponent(id)}`);
  expect([204, 404], `clean up theme ${id}: ${JSON.stringify(result.body)}`).toContain(result.status);
}

/** Creates one `ui-messages` row of a message set (spec R11); returns its id. */
export async function createSetMessage(
  request: APIRequestContext,
  messageSet: string,
  key: string,
  area: 'app' | 'setup' | 'identity',
  text: string,
): Promise<string> {
  const result = await call(request, admin, 'POST', '/api/ui-messages', {
    data: { type: 'ui-messages', attributes: { key, locale: 'en', area, text, messageSet } },
  });
  expect(result.status, `message ${key} in ${messageSet}: ${JSON.stringify(result.body)}`).toBe(201);
  return resourceOf(result).id;
}

export async function dropMessages(request: APIRequestContext, ids: readonly string[]): Promise<void> {
  for (const id of ids) {
    const result = await call(request, admin, 'DELETE', `/api/ui-messages/${encodeURIComponent(id)}`);
    expect([204, 404], `clean up message ${id}: ${JSON.stringify(result.body)}`).toContain(result.status);
  }
}

// ---------------------------------------------------------------------------------------------
// Signed-in callers bound at a node (spec R10–R12).
// ---------------------------------------------------------------------------------------------

export function signInClient(): OidcClient {
  return oidcClient as OidcClient;
}

/** An access token of `person` bound to `assignmentId`: `prompt=select_account`, then the pick. */
export async function tokenAt(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  person: Person,
  assignmentId: string,
): Promise<string> {
  const browser = await Browser.open(playwright);
  try {
    const { stop, flow } = await signIn(browser, signInClient(), person, { prompt: 'select_account' });
    expect(pickerOf(stop.page), 'prompt=select_account shows the picker').not.toBeNull();
    const done = await choose(browser, stop.page, signInClient(), assignmentId);
    const token = (await redeem(request, done, flow)).accessToken;
    expect(claimsOf(token).org_assignment, 'bound where the case expects').toBe(claimId(assignmentId));
    return token;
  } finally {
    await browser.dispose();
  }
}

/** The caller's effective client settings, by key: value and source (`GET /api/me/settings`). */
export async function mySettings(request: APIRequestContext, client: Client, keys: readonly string[]): Promise<Map<string, Effective>> {
  const result = await call(request, client, 'GET', `/api/me/settings?filter[key][in]=${keys.map(encodeURIComponent).join(',')}`);
  expectStatus(result, 200);
  const found = new Map<string, Effective>();
  for (const row of resourcesOf(result)) {
    const key = String(row.attributes.key ?? row.id);
    found.set(key, {
      value: row.attributes.value,
      source: isRecord(row.attributes.source) ? row.attributes.source : {},
      chain: [],
    });
  }
  return found;
}

/** The caller's manifest: its `home` attribute and the name of its included theme, if any. */
export async function manifestOf(request: APIRequestContext, client: Client): Promise<{ home: unknown; theme: string | null }> {
  // The manifest takes no query parameters, and always includes its theme (spec p2/23 → Manifest).
  const result = await call(request, client, 'GET', '/api/ui/manifest');
  expectStatus(result, 200);
  const data = isRecord(result.body.data) ? result.body.data : {};
  const attributes = isRecord(data.attributes) ? data.attributes : {};
  const included = Array.isArray(result.body.included) ? result.body.included.filter(isRecord) : [];
  const theme = included.find((item) => item.type === 'ui-themes');
  const themeAttributes = theme !== undefined && isRecord(theme.attributes) ? theme.attributes : {};
  return { home: attributes.home, theme: typeof themeAttributes.name === 'string' ? themeAttributes.name : null };
}

/** The caller's message catalog (`GET /api/ui/messages`): key → text. */
export async function messagesOf(request: APIRequestContext, client: Client): Promise<Record<string, unknown>> {
  const result = await call(request, client, 'GET', '/api/ui/messages');
  expectStatus(result, 200);
  const data = isRecord(result.body.data) ? result.body.data : {};
  const attributes = isRecord(data.attributes) ? data.attributes : {};
  return isRecord(attributes.messages) ? attributes.messages : {};
}
