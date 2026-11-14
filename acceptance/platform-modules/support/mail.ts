/**
 * Mail, suppression and unsubscribe helpers for spec p5/13. Not a test file.
 *
 * Templates are core's `message-templates` (spec p2/07), with spec p5/13's `transactional`
 * attribute; a send is kn-notify's `POST /api/notify/email-messages`; the suppression list is the
 * `email-suppressions` collection of kn-notify's package (generic record API); the mail itself is
 * read from the stack's Mailpit over its HTTP API (`/api/v1/…`), so every recipient is a fresh
 * `@example.com` address no other case uses.
 *
 * Environment (besides ./api.ts):
 *   MAILPIT_URL      required by every case that reads a mail. The stack's Mailpit API base:
 *                    "http://localhost:8025" on a dev stack, "http://mailpit:8025" from the gate
 *                    runner on the stack's network. A case fails without it, never skips.
 *   MAIL_TIMEOUT_MS  optional. How long a case waits for a mail or a message status (default 30000).
 */
import { randomUUID } from 'node:crypto';
import { expect, type APIRequestContext } from '@playwright/test';

import { call, create, isRecord, optional, resourceOf, resourcesOf, show, type Client, type Resource } from './api';
import { registerSecret } from './run-secrets';

const MAILPIT_URL = optional('MAILPIT_URL')?.replace(/\/+$/, '') ?? null;
export const MAIL_TIMEOUT_MS = Number(optional('MAIL_TIMEOUT_MS') ?? '30000');

export const TEMPLATES = '/api/message-templates';
export const MESSAGES = '/api/notify/email-messages';
export const SUPPRESSIONS = '/api/email-suppressions';

/** A recipient no other case and no other run uses (lower case). */
export function freshRecipient(domain = 'example.com'): string {
  return `acc-p513-${Date.now().toString(36)}-${randomUUID().slice(0, 8)}@${domain}`;
}

/** A template key no other case uses (spec p2/07's key grammar). */
export function freshKey(): string {
  return `acc.p513_${Date.now().toString(36)}_${randomUUID().slice(0, 6).replace(/-/g, '')}`;
}

/** Creates a tenant template (`transactional` as given) and returns its key and id; the caller deletes it. */
export async function createTemplate(
  request: APIRequestContext,
  client: Client,
  transactional: boolean,
): Promise<{ readonly key: string; readonly id: string }> {
  const key = freshKey();
  const created = await create(request, client, TEMPLATES, 'message-templates', {
    key,
    locale: 'en',
    name: `Acceptance ${key}`,
    subject: transactional ? 'Your receipt' : 'Our news',
    html: '<p>Hello from {{ tenant.name }}.</p>',
    text: 'Hello.',
    variables: { type: 'object', properties: {} },
    transactional,
  });
  expect(created.status, show(created)).toBe(201);
  return { key, id: resourceOf(created).id };
}

/** Deletes a template; any status is accepted (cleanup). */
export async function deleteTemplate(request: APIRequestContext, client: Client, id: string): Promise<void> {
  await call(request, client, 'DELETE', `${TEMPLATES}/${id}`);
}

/** Sends one mail of `templateKey` to `to` through the public send; asserts 201 and returns the message. */
export async function send(request: APIRequestContext, client: Client, to: string, templateKey: string): Promise<Resource> {
  const result = await create(request, client, MESSAGES, 'email-messages', { to, templateKey });
  expect(result.status, show(result)).toBe(201);
  return resourceOf(result);
}

/** One `email-messages` resource (asserts 200). */
export async function message(request: APIRequestContext, client: Client, id: string): Promise<Resource> {
  const result = await call(request, client, 'GET', `${MESSAGES}/${id}`);
  expect(result.status, show(result)).toBe(200);
  return resourceOf(result);
}

/** Reads a message until its status is one of `statuses`; returns it. */
export async function messageIn(
  request: APIRequestContext,
  client: Client,
  id: string,
  statuses: readonly string[],
): Promise<Resource> {
  const deadline = Date.now() + MAIL_TIMEOUT_MS;
  for (;;) {
    const found = await message(request, client, id);
    if (statuses.includes(String(found.attributes.status))) return found;
    if (Date.now() > deadline) {
      throw new Error(`message ${id} is ${String(found.attributes.status)} after ${MAIL_TIMEOUT_MS} ms, expected ${statuses.join(' or ')}`);
    }
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
}

// ---------------------------------------------------------------------------------------------
// The suppression list (`email-suppressions`, generic record API)
// ---------------------------------------------------------------------------------------------

/** The suppression records whose `address` equals `address` ignoring ASCII case. */
export async function suppressionsOf(request: APIRequestContext, client: Client, address: string): Promise<Resource[]> {
  const result = await call(request, client, 'GET', `${SUPPRESSIONS}?page%5Bsize%5D=100&sort=-createdAt`);
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result).filter((row) => String(row.attributes.address).toLowerCase() === address.toLowerCase());
}

/** Waits until `address` has a suppression record and returns it (one record expected). */
export async function waitForSuppression(request: APIRequestContext, client: Client, address: string): Promise<Resource> {
  const deadline = Date.now() + MAIL_TIMEOUT_MS;
  for (;;) {
    const rows = await suppressionsOf(request, client, address);
    if (rows.length > 0) {
      expect(rows.length, `one suppression of ${address}`).toBe(1);
      return rows[0];
    }
    if (Date.now() > deadline) throw new Error(`no suppression of ${address} after ${MAIL_TIMEOUT_MS} ms`);
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
}

/** Creates a suppression record as `client`; returns the answer (the caller asserts). */
export function addSuppression(request: APIRequestContext, client: Client, address: string, reason = 'MANUAL') {
  return create(request, client, SUPPRESSIONS, 'email-suppressions', { address, reason });
}

/** Deletes every suppression record of `address` (cleanup; any status is accepted). */
export async function clearSuppressions(request: APIRequestContext, client: Client, address: string): Promise<void> {
  for (const row of await suppressionsOf(request, client, address)) {
    await call(request, client, 'DELETE', `${SUPPRESSIONS}/${row.id}`);
  }
}

// ---------------------------------------------------------------------------------------------
// Mailpit
// ---------------------------------------------------------------------------------------------

export interface Mail {
  readonly id: string;
  readonly subject: string;
  readonly headers: Record<string, string[]>;
}

function mailpit(): string {
  if (MAILPIT_URL === null) {
    throw new Error("MAILPIT_URL is required for the mail cases: the stack's Mailpit API (support/mail.ts)");
  }
  return MAILPIT_URL;
}

async function mailpitJson(request: APIRequestContext, path: string): Promise<Record<string, unknown>> {
  const response = await request.get(`${mailpit()}${path}`, { failOnStatusCode: false });
  expect(response.status(), `Mailpit ${path}`).toBe(200);
  const body: unknown = await response.json();
  return isRecord(body) ? body : {};
}

/** The ids of the mails Mailpit holds for `to`. */
export async function mailIdsTo(request: APIRequestContext, to: string): Promise<string[]> {
  const body = await mailpitJson(request, `/api/v1/search?query=${encodeURIComponent(`to:"${to}"`)}`);
  const messages = Array.isArray(body.messages) ? body.messages.filter(isRecord) : [];
  return messages.map((item) => String(item.ID));
}

async function readMail(request: APIRequestContext, id: string): Promise<Mail> {
  const body = await mailpitJson(request, `/api/v1/message/${encodeURIComponent(id)}`);
  const headersBody = await mailpitJson(request, `/api/v1/message/${encodeURIComponent(id)}/headers`);
  const headers: Record<string, string[]> = {};
  for (const [name, values] of Object.entries(headersBody)) {
    headers[name.toLowerCase()] = Array.isArray(values) ? values.map(String) : [String(values)];
  }
  return { id, subject: String(body.Subject ?? ''), headers };
}

/** Waits for exactly one mail to `to` and reads it. */
export async function waitForMail(request: APIRequestContext, to: string): Promise<Mail> {
  const deadline = Date.now() + MAIL_TIMEOUT_MS;
  for (;;) {
    const ids = await mailIdsTo(request, to);
    if (ids.length > 0) {
      expect(ids.length, `one mail to ${to}`).toBe(1);
      return readMail(request, ids[0]);
    }
    if (Date.now() > deadline) throw new Error(`no mail to ${to} after ${MAIL_TIMEOUT_MS} ms`);
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
}

/** Asserts that no mail to `to` arrives within `ms`. */
export async function expectNoMail(request: APIRequestContext, to: string, ms = 3000): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
  expect(await mailIdsTo(request, to), `no mail to ${to}`).toEqual([]);
}

/**
 * The one-click URL of a mail's `List-Unsubscribe` header (spec p5/13 C6): the header holds
 * exactly one `<…>` URI, and it is not `mailto:`. Its token is registered as a run secret.
 */
export function unsubscribeUrl(mail: Mail): string {
  const values = mail.headers['list-unsubscribe'] ?? [];
  expect(values.length, 'one List-Unsubscribe header').toBe(1);
  const uris = [...values[0].matchAll(/<([^>]*)>/g)].map((match) => match[1]);
  expect(uris.length, `one URI in ${values[0]}`).toBe(1);
  const url = new URL(uris[0]);
  const token = url.searchParams.get('t');
  expect(token, 'the t parameter').not.toBeNull();
  registerSecret(token as string);
  return url.toString();
}

/** `url` with its token's last character changed: a token that no longer verifies. */
export function tampered(url: string): string {
  const parsed = new URL(url);
  const token = parsed.searchParams.get('t') ?? '';
  const last = token.slice(-1);
  parsed.searchParams.set('t', `${token.slice(0, -1)}${last === 'A' ? 'B' : 'A'}`);
  return parsed.toString();
}

/** RFC 8058's one-click body, as a mail provider posts it. */
export const ONE_CLICK = {
  headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
  body: 'List-Unsubscribe=One-Click',
} as const;
