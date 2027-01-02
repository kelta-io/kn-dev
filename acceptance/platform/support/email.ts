/**
 * P2.07 — kn-notify's email send, log and templates, for ../tests/email.spec.ts
 * (spec: kn-dev/specs/p2/07-notify-minimal.md). Not a test file.
 *
 * Status (2026-11-02): written with the spec; not yet run. Every case skips until slice p2/07 is
 * built (`forSlice('p2/07')` on each describe, ./slices.ts).
 *
 * Kelta Next only. The API is kn-notify's `/api/notify/email-messages` (spec → Public API) and
 * core's generic `/api/message-templates`; the mail itself is read from the stack's Mailpit over
 * its HTTP API (`/api/v1/…`), so every recipient is a fresh `@example.com` address no other case
 * uses.
 *
 * Environment (besides support/settings.ts: API_BASE_URL, ADMIN_TOKEN, MEMBER_TOKEN,
 * TENANT_B_BASE_URL, TENANT_B_TOKEN, SETTLE_MS):
 *   MAILPIT_URL       required by the cases that read mail. The stack's Mailpit API base:
 *                     "http://localhost:8025" on a dev stack, "http://mailpit:8025" from the gate
 *                     runner on the stack's network. The stack's `notify.smtp.*` platform values
 *                     point kn-notify at the same Mailpit (spec → Wiring).
 *   MAIL_TIMEOUT_MS   optional. How long a case waits for a mail or a log status (default 30000).
 *
 * ADMIN_TOKEN's user has the System Administrator profile, which kn-notify's package grants
 * SEND_EMAIL and VIEW_EMAIL_LOG (spec → Permissions); MEMBER_TOKEN's has neither.
 */
import { randomUUID } from 'node:crypto';
import { expect, type APIRequestContext } from '@playwright/test';

import { call, isRecord, resourceOf, resourcesOf, type ApiResult, type Client } from './settings';

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

export const MAILPIT_URL = optional('MAILPIT_URL')?.replace(/\/+$/, '') ?? null;
export const MAIL_TIMEOUT_MS = Number(optional('MAIL_TIMEOUT_MS') ?? '30000');

export const WAITS = {
  mailpit: "needs MAILPIT_URL: the stack's Mailpit API (spec → Wiring)",
  tenantB: 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN: a second tenant',
} as const;

export const MESSAGES = '/api/notify/email-messages';
export const TEMPLATES = '/api/message-templates';

/** A recipient no other case and no other run uses. */
export function freshRecipient(domain = 'example.com'): string {
  return `acc-p207-${Date.now().toString(36)}-${randomUUID().slice(0, 8)}@${domain}`;
}

/** A template key no other case uses (the key grammar: lower-case dotted words). */
export function freshKey(): string {
  return `acc.p207_${Date.now().toString(36)}_${randomUUID().slice(0, 6).replace(/-/g, '')}`;
}

// ---------------------------------------------------------------------------------------------
// Templates (core's generic record API)
// ---------------------------------------------------------------------------------------------

export interface TemplateInput {
  readonly key: string;
  readonly locale?: string;
  readonly name?: string;
  readonly subject: string;
  /** The HTML part; a designed mail (spec p8/45) has a `body` of blocks in its place. */
  readonly html?: string;
  readonly body?: { readonly blocks: readonly unknown[] };
  readonly text?: string;
  readonly variables?: Record<string, unknown>;
}

export function templateBody(input: TemplateInput): unknown {
  const attributes: Record<string, unknown> = {
    key: input.key,
    locale: input.locale ?? 'en',
    name: input.name ?? `Acceptance ${input.key}`,
    subject: input.subject,
    variables: input.variables ?? { type: 'object', properties: {} },
  };
  for (const part of ['html', 'body', 'text'] as const) {
    if (input[part] !== undefined) {
      attributes[part] = input[part];
    }
  }
  return { data: { type: 'message-templates', attributes } };
}

/** Creates a tenant template and returns its id; the caller deletes it. */
export async function createTemplate(request: APIRequestContext, client: Client, input: TemplateInput): Promise<string> {
  const result = await call(request, client, 'POST', TEMPLATES, templateBody(input));
  expect(result.status, JSON.stringify(result.body)).toBe(201);
  return resourceOf(result).id;
}

export async function deleteTemplate(request: APIRequestContext, client: Client, id: string): Promise<void> {
  const result = await call(request, client, 'DELETE', `${TEMPLATES}/${id}`);
  expect([204, 404], JSON.stringify(result.body)).toContain(result.status);
}

/** The tenant's row of a package template (`user.password_changed`, `en`). */
export async function templateRow(
  request: APIRequestContext,
  client: Client,
  key: string,
  locale: string,
): Promise<{ id: string; attributes: Record<string, unknown> }> {
  const query = `filter[key]=${encodeURIComponent(key)}&filter[locale]=${encodeURIComponent(locale)}`;
  const result = await call(request, client, 'GET', `${TEMPLATES}?${query}`);
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const rows = resourcesOf(result);
  expect(rows.length, `one ${key}:${locale} row`).toBe(1);
  return { id: rows[0].id, attributes: rows[0].attributes };
}

// ---------------------------------------------------------------------------------------------
// Sends and the log (kn-notify)
// ---------------------------------------------------------------------------------------------

export interface SendInput {
  readonly to: string;
  readonly templateKey: string;
  readonly locale?: string;
  readonly variables?: Record<string, unknown>;
  readonly record?: { readonly type: string; readonly id: string };
}

export function sendBody(input: SendInput): unknown {
  const attributes: Record<string, unknown> = { to: input.to, templateKey: input.templateKey };
  if (input.locale !== undefined) {
    attributes.locale = input.locale;
  }
  if (input.variables !== undefined) {
    attributes.variables = input.variables;
  }
  const data: Record<string, unknown> = { type: 'email-messages', attributes };
  if (input.record !== undefined) {
    data.relationships = { record: { data: { type: input.record.type, id: input.record.id } } };
  }
  return { data };
}

export interface Sent extends ApiResult {
  /** The `Location` header, or null. */
  readonly location: string | null;
}

/** POST /api/notify/email-messages, keeping the Location header. */
export async function send(request: APIRequestContext, client: Client, input: SendInput): Promise<Sent> {
  if (client.base === '' || client.token === '' || client.token === null) {
    throw new Error(`${client.label}: API_BASE_URL and its token are required (see support/settings.ts)`);
  }
  const response = await request.fetch(`${client.base}${MESSAGES}`, {
    method: 'POST',
    headers: {
      Accept: 'application/vnd.api+json',
      'Content-Type': 'application/vnd.api+json',
      Authorization: `Bearer ${client.token}`,
    },
    data: JSON.stringify(sendBody(input)),
    failOnStatusCode: false,
  });
  const text = await response.text();
  let parsed: unknown = {};
  if (text.trim() !== '') {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = { raw: text };
    }
  }
  return {
    status: response.status(),
    body: isRecord(parsed) ? parsed : { value: parsed },
    location: response.headers()['location'] ?? null,
  };
}

/** Reads a message until its status is one of `statuses`; returns its last attributes. */
export async function waitForStatus(
  request: APIRequestContext,
  client: Client,
  id: string,
  statuses: readonly string[],
): Promise<Record<string, unknown>> {
  const deadline = Date.now() + MAIL_TIMEOUT_MS;
  let last: Record<string, unknown> = {};
  for (;;) {
    const result = await call(request, client, 'GET', `${MESSAGES}/${id}`);
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    last = resourceOf(result).attributes;
    if (statuses.includes(String(last.status))) {
      return last;
    }
    if (Date.now() > deadline) {
      throw new Error(`message ${id} is ${String(last.status)} after ${MAIL_TIMEOUT_MS} ms, expected ${statuses.join(' or ')}`);
    }
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
}

// ---------------------------------------------------------------------------------------------
// Mailpit
// ---------------------------------------------------------------------------------------------

export interface Mail {
  readonly id: string;
  readonly subject: string;
  readonly from: string;
  readonly fromName: string;
  readonly to: string[];
  readonly html: string;
  readonly text: string;
  readonly headers: Record<string, string[]>;
}

function mailpit(): string {
  if (MAILPIT_URL === null) {
    throw new Error(WAITS.mailpit);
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
  return messages.map((message) => String(message.ID));
}

export async function readMail(request: APIRequestContext, id: string): Promise<Mail> {
  const body = await mailpitJson(request, `/api/v1/message/${encodeURIComponent(id)}`);
  const headersBody = await mailpitJson(request, `/api/v1/message/${encodeURIComponent(id)}/headers`);
  const from = isRecord(body.From) ? body.From : {};
  const to = Array.isArray(body.To) ? body.To.filter(isRecord) : [];
  const headers: Record<string, string[]> = {};
  for (const [name, values] of Object.entries(headersBody)) {
    headers[name.toLowerCase()] = Array.isArray(values) ? values.map(String) : [String(values)];
  }
  return {
    id,
    subject: String(body.Subject ?? ''),
    from: String(from.Address ?? ''),
    fromName: String(from.Name ?? ''),
    to: to.map((address) => String(address.Address ?? '')),
    html: String(body.HTML ?? ''),
    text: String(body.Text ?? ''),
    headers,
  };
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
    if (Date.now() > deadline) {
      throw new Error(`no mail to ${to} after ${MAIL_TIMEOUT_MS} ms`);
    }
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
}

/** Asserts that no mail to `to` arrives within `ms`. */
export async function expectNoMail(request: APIRequestContext, to: string, ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
  expect(await mailIdsTo(request, to), `no mail to ${to}`).toEqual([]);
}
