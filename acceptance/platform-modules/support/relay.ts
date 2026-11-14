/**
 * Helpers for the tenant relay cases (spec p5/12). Not a test file.
 *
 * The relay is five tenant settings (`notify.relay.*`), written through the settings API's stored
 * values (`/api/admin/setting-values`, spec p2/40) and read back with their definition
 * (`/api/admin/settings/{key}`). The login is a tenant `credentials` item of type `smtp-login`
 * (spec p3/05). A test send is `POST /api/notify/email-messages` of the seeded template
 * `notify.relay_test`; the log's `relay` names the relay that carried it. Mail is read from two
 * Mailpits over their HTTP API: the stack's platform relay (`MAILPIT_URL`) and the tenant relay
 * stand-in `mailpit-relay` (`RELAY_MAILPIT_URL`), so each case proves where its mail went and
 * where it did not.
 *
 * Environment (besides ./api.ts):
 *   MAILPIT_URL        required. The platform relay's Mailpit API: "http://localhost:8025" on a dev
 *                      stack, "http://mailpit:8025" from the gate runner.
 *   RELAY_MAILPIT_URL  required. The relay stand-in's Mailpit API: "http://localhost:8026" on a
 *                      dev stack, "http://mailpit-relay:8025" from the gate runner.
 *   RELAY_HOST         optional. The stand-in's SMTP host as the stack reaches it (default
 *                      "mailpit-relay"); its `host:587` is in `net.egress.allowed-hosts`.
 *   RELAY_PORT         optional. Its SMTP port (default 587, STARTTLS required).
 *   RELAY_USERNAME     required. The stand-in's test-only login (compose/mailpit-relay/).
 *   RELAY_PASSWORD     required. Registered as a run secret.
 *   RELAY_BLOCKED_HOST optional. A host on the stack's private network that is not in
 *                      `net.egress.allowed-hosts` (default "mailpit": the platform relay).
 *   MAIL_TIMEOUT_MS    optional. How long a case waits for a mail or a message status (default 30000).
 *   A case fails without a required variable, never skips.
 */
import { randomUUID } from 'node:crypto';
import { expect, type APIRequestContext } from '@playwright/test';

import { call, create, isRecord, resourceOf, resourcesOf, show, type ApiResult, type Client, type Resource } from './api';
import { registerSecret } from './run-secrets';

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

function required(name: string): string {
  const value = optional(name);
  if (value === null) throw new Error(`${name} is required for the tenant relay cases (support/relay.ts)`);
  return value;
}

export const MAIL_TIMEOUT_MS = Number(optional('MAIL_TIMEOUT_MS') ?? '30000');

export const RELAY_KEYS = [
  'notify.relay.host',
  'notify.relay.port',
  'notify.relay.tls',
  'notify.relay.credential',
  'notify.relay.from-address',
] as const;
export type RelayKey = (typeof RELAY_KEYS)[number];

export const TEST_TEMPLATE = 'notify.relay_test';
export const MESSAGES = '/api/notify/email-messages';
const VALUES = '/api/admin/setting-values';

/** The stand-in relay as the stack reaches it. */
export function relayHost(): string {
  return optional('RELAY_HOST') ?? 'mailpit-relay';
}

export function relayPort(): number {
  return Number(optional('RELAY_PORT') ?? '587');
}

export function blockedHost(): string {
  return optional('RELAY_BLOCKED_HOST') ?? 'mailpit';
}

/** The stand-in's login: its username and its password (a run secret). */
export function relayLogin(): { username: string; password: string } {
  return { username: required('RELAY_USERNAME'), password: registerSecret(required('RELAY_PASSWORD')) };
}

/** A recipient no other case and no other run uses. */
export function freshRecipient(): string {
  return `acc-p512-${Date.now().toString(36)}-${randomUUID().slice(0, 8)}@example.com`;
}

/** A From address of the relay tenant's own domain, for C10's From check. */
export function tenantFromAddress(): string {
  return `relay-${randomUUID().slice(0, 8)}@tenant.example.com`;
}

/** A credential name no other case uses (spec p3/05 C2's grammar). */
export function freshCredentialName(): string {
  return `acc-relay-${Date.now().toString(36)}-${randomUUID().slice(0, 6)}`;
}

// ---------------------------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------------------------

/** The id of `key`'s stored tenant value, or null. */
async function storedId(request: APIRequestContext, client: Client, key: string): Promise<string | null> {
  const result = await call(request, client, 'GET', `${VALUES}?filter%5Bkey%5D=${encodeURIComponent(key)}&filter%5Bscope%5D=tenant`);
  if (result.status !== 200) return null;
  return resourcesOf(result).find((row) => row.attributes.key === key && row.attributes.scope === 'tenant')?.id ?? null;
}

/** Writes `key`'s tenant value (PATCH the stored one, else POST); asserts nothing. */
export async function writeTenantValue(
  request: APIRequestContext,
  client: Client,
  key: string,
  value: unknown,
): Promise<ApiResult> {
  const id = await storedId(request, client, key);
  if (id !== null) {
    return call(request, client, 'PATCH', `${VALUES}/${id}`, { data: { type: 'setting-values', id, attributes: { value } } });
  }
  return create(request, client, VALUES, 'setting-values', { scope: 'tenant', key, value });
}

/** Writes `key`'s tenant value and expects it stored. */
export async function setTenantValue(request: APIRequestContext, client: Client, key: string, value: unknown): Promise<void> {
  const result = await writeTenantValue(request, client, key, value);
  expect([200, 201], `${client.label} write ${key}: ${show(result)}`).toContain(result.status);
}

/** Removes `key`'s tenant value, if one is stored (the default holds again). */
export async function clearTenantValue(request: APIRequestContext, client: Client, key: string): Promise<void> {
  const id = await storedId(request, client, key);
  if (id === null) return;
  const removed = await call(request, client, 'DELETE', `${VALUES}/${id}`);
  expect(removed.status, `${client.label} DELETE ${key}: ${show(removed)}`).toBe(204);
}

/** Removes every relay value: the tenant sends through the platform relay again. */
export async function clearRelay(request: APIRequestContext, client: Client): Promise<void> {
  for (const key of RELAY_KEYS) await clearTenantValue(request, client, key);
}

/** The effective setting `key` with its definition, as a tenant admin reads it. */
export async function readSetting(request: APIRequestContext, client: Client, key: string): Promise<Record<string, unknown>> {
  const result = await call(request, client, 'GET', `/api/admin/settings/${encodeURIComponent(key)}`);
  expect(result.status, `${client.label} GET ${key}: ${show(result)}`).toBe(200);
  return resourceOf(result).attributes;
}

export interface RelayConfig {
  readonly host?: string;
  readonly port?: number;
  readonly tls?: string;
  readonly credential?: string | null;
  readonly fromAddress?: string | null;
}

/** Sets the relay tenant's relay: each given member is written, the rest are left as they are. */
export async function setRelay(request: APIRequestContext, client: Client, config: RelayConfig): Promise<void> {
  if (config.port !== undefined) await setTenantValue(request, client, 'notify.relay.port', config.port);
  if (config.tls !== undefined) await setTenantValue(request, client, 'notify.relay.tls', config.tls);
  if (config.credential !== undefined) await setTenantValue(request, client, 'notify.relay.credential', config.credential);
  if (config.fromAddress !== undefined) await setTenantValue(request, client, 'notify.relay.from-address', config.fromAddress);
  // The host last: it is what turns the tenant relay on.
  if (config.host !== undefined) await setTenantValue(request, client, 'notify.relay.host', config.host);
}

// ---------------------------------------------------------------------------------------------
// The login (spec p3/05)
// ---------------------------------------------------------------------------------------------

/** Creates a tenant `smtp-login` credential; asserts 201 and that the password is not answered. */
export async function createLogin(
  request: APIRequestContext,
  client: Client,
  host: string,
  username: string,
  password: string,
): Promise<Resource> {
  const created = await create(request, client, '/api/credentials', 'credentials', {
    name: freshCredentialName(),
    credentialType: 'smtp-login',
    description: 'Acceptance relay login',
    properties: { host, username },
    secret: { password },
  });
  expect(created.status, show(created)).toBe(201);
  expect(JSON.stringify(created.body).includes(password), `the password leaked: ${show(created)}`).toBe(false);
  return resourceOf(created);
}

/** Deletes a credential; any status is accepted (cleanup). */
export async function dropLogin(request: APIRequestContext, client: Client, id: string | null): Promise<void> {
  if (id !== null) await call(request, client, 'DELETE', `/api/credentials/${id}`);
}

/** POST /api/credential-tests for `credentialId`; asserts nothing. */
export function testLogin(request: APIRequestContext, client: Client, credentialId: string): Promise<ApiResult> {
  return create(request, client, '/api/credential-tests', 'credential-tests', {}, {
    credential: { data: { type: 'credentials', id: credentialId } },
  });
}

// ---------------------------------------------------------------------------------------------
// Sends and the log
// ---------------------------------------------------------------------------------------------

/** Sends the relay test template to `to`; asserts 201 and returns the message id. */
export async function testSend(request: APIRequestContext, client: Client, to: string): Promise<string> {
  const sent = await create(request, client, MESSAGES, 'email-messages', { to, templateKey: TEST_TEMPLATE });
  expect(sent.status, show(sent)).toBe(201);
  return resourceOf(sent).id;
}

/** Reads a message until its status is `SENT` or `FAILED`; returns it. */
export async function finalMessage(request: APIRequestContext, client: Client, id: string): Promise<Resource> {
  const deadline = Date.now() + MAIL_TIMEOUT_MS;
  for (;;) {
    const result = await call(request, client, 'GET', `${MESSAGES}/${id}`);
    expect(result.status, show(result)).toBe(200);
    const found = resourceOf(result);
    if (found.attributes.status === 'SENT' || found.attributes.status === 'FAILED') return found;
    if (Date.now() > deadline) {
      throw new Error(`message ${id} is ${String(found.attributes.status)} after ${MAIL_TIMEOUT_MS} ms`);
    }
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
}

/** Reads the log until a message to `to` has a final status; returns it. */
export async function finalMessageTo(request: APIRequestContext, client: Client, to: string): Promise<Resource> {
  const deadline = Date.now() + MAIL_TIMEOUT_MS;
  for (;;) {
    const result = await call(request, client, 'GET', `${MESSAGES}?filter%5Bto%5D=${encodeURIComponent(to)}`);
    expect(result.status, show(result)).toBe(200);
    const found = resourcesOf(result).find((row) => row.attributes.status === 'SENT' || row.attributes.status === 'FAILED');
    if (found !== undefined) return found;
    if (Date.now() > deadline) throw new Error(`no final message to ${to} after ${MAIL_TIMEOUT_MS} ms`);
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
}

/** Asserts a `FAILED` message whose `lastError` starts with `code`, and that it names no address. */
export function expectFailedWith(message: Resource, code: string, to: string): void {
  expect(message.attributes.status, JSON.stringify(message.attributes)).toBe('FAILED');
  expect(String(message.attributes.lastError)).toMatch(new RegExp(`^${code}`));
  expect(String(message.attributes.lastError)).not.toContain(to);
}

// ---------------------------------------------------------------------------------------------
// Mailpit: the platform relay and the relay stand-in
// ---------------------------------------------------------------------------------------------

export type Mailbox = 'platform' | 'tenant';

function mailpitBase(box: Mailbox): string {
  return required(box === 'platform' ? 'MAILPIT_URL' : 'RELAY_MAILPIT_URL').replace(/\/+$/, '');
}

async function mailpitJson(request: APIRequestContext, box: Mailbox, path: string): Promise<Record<string, unknown>> {
  const response = await request.get(`${mailpitBase(box)}${path}`, { failOnStatusCode: false });
  expect(response.status(), `Mailpit (${box}) ${path}`).toBe(200);
  const body: unknown = await response.json();
  return isRecord(body) ? body : {};
}

async function mailIdsTo(request: APIRequestContext, box: Mailbox, to: string): Promise<string[]> {
  const body = await mailpitJson(request, box, `/api/v1/search?query=${encodeURIComponent(`to:"${to}"`)}`);
  const messages = Array.isArray(body.messages) ? body.messages.filter(isRecord) : [];
  return messages.map((item) => String(item.ID));
}

export interface Mail {
  readonly subject: string;
  readonly from: string;
}

/** Waits for exactly one mail to `to` in `box` and reads its subject and From address. */
export async function waitForMail(request: APIRequestContext, box: Mailbox, to: string): Promise<Mail> {
  const deadline = Date.now() + MAIL_TIMEOUT_MS;
  for (;;) {
    const ids = await mailIdsTo(request, box, to);
    if (ids.length > 0) {
      expect(ids.length, `one mail to ${to} at the ${box} relay`).toBe(1);
      const body = await mailpitJson(request, box, `/api/v1/message/${encodeURIComponent(ids[0])}`);
      const from = isRecord(body.From) ? String(body.From.Address ?? '') : '';
      return { subject: String(body.Subject ?? ''), from };
    }
    if (Date.now() > deadline) throw new Error(`no mail to ${to} at the ${box} relay after ${MAIL_TIMEOUT_MS} ms`);
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
}

/** Asserts that `box` holds no mail to `to`. Call it after the message reached a final status. */
export async function expectNoMail(request: APIRequestContext, box: Mailbox, to: string): Promise<void> {
  expect(await mailIdsTo(request, box, to), `no mail to ${to} at the ${box} relay`).toEqual([]);
}
