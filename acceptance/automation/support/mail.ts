/**
 * Mail helpers for the email step (spec p3/10). Not a test file.
 *
 * Templates are core's `message-templates` (spec p2/07), written through the generic API; the log
 * is kn-notify's `/api/notify/email-messages`; the mail itself is read from the stack's Mailpit
 * over its HTTP API (`/api/v1/…`), so every recipient is a fresh `@example.com` address no other
 * case uses.
 *
 * Environment (besides ./api.ts):
 *   MAILPIT_URL      required by every email-step case. The stack's Mailpit API base:
 *                    "http://localhost:8025" on a dev stack, "http://mailpit:8025" from the gate
 *                    runner on the stack's network. A case fails without it, never skips.
 *   MAIL_TIMEOUT_MS  optional. How long a case waits for a mail or a message status (default 30000).
 */
import { randomUUID } from 'node:crypto';
import { expect, type APIRequestContext } from '@playwright/test';

import { call, create, isRecord, resourceOf, show, type Client, type Resource } from './api';
import { sliceBuilt } from './slices';

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

const MAILPIT_URL = optional('MAILPIT_URL')?.replace(/\/+$/, '') ?? null;
export const MAIL_TIMEOUT_MS = Number(optional('MAIL_TIMEOUT_MS') ?? '30000');

/**
 * The email step's tool key: `kn-notify.email` once the stack has built slice p4/07 (kn-notify on
 * module v2, spec p4/07 C20), spec p3/10's `notify.email` before.
 */
export const EMAIL_TOOL = sliceBuilt('p4/07') ? 'kn-notify.email' : 'notify.email';

export const TEMPLATES = '/api/message-templates';
export const MESSAGES = '/api/notify/email-messages';

/** A recipient no other case and no other run uses. */
export function freshRecipient(domain = 'example.com'): string {
  return `acc-p310-${Date.now().toString(36)}-${randomUUID().slice(0, 8)}@${domain}`;
}

/** A template key no other case uses (spec p2/07's key grammar: lower-case dotted words). */
export function freshKey(): string {
  return `acc.p310_${Date.now().toString(36)}_${randomUUID().slice(0, 6).replace(/-/g, '')}`;
}

export interface TemplateInput {
  readonly key: string;
  readonly locale?: string;
  readonly subject: string;
  readonly html: string;
  readonly text?: string;
  readonly variables?: Record<string, unknown>;
}

/** Creates a tenant template and returns its id; the caller deletes it. */
export async function createTemplate(request: APIRequestContext, client: Client, input: TemplateInput): Promise<string> {
  const attributes: Record<string, unknown> = {
    key: input.key,
    locale: input.locale ?? 'en',
    name: `Acceptance ${input.key}`,
    subject: input.subject,
    html: input.html,
    variables: input.variables ?? { type: 'object', properties: {} },
  };
  if (input.text !== undefined) attributes.text = input.text;
  const created = await create(request, client, TEMPLATES, 'message-templates', attributes);
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created).id;
}

/** Deletes a template; any status is accepted (cleanup). */
export async function deleteTemplate(request: APIRequestContext, client: Client, id: string): Promise<void> {
  await call(request, client, 'DELETE', `${TEMPLATES}/${id}`);
}

/** A variables schema whose every property is a required string. */
export function stringVariables(...names: string[]): Record<string, unknown> {
  return {
    type: 'object',
    properties: Object.fromEntries(names.map((name) => [name, { type: 'string' }])),
    required: names,
  };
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
// Mailpit
// ---------------------------------------------------------------------------------------------

export interface Mail {
  readonly id: string;
  readonly subject: string;
  readonly to: string[];
  readonly html: string;
  readonly text: string;
  readonly headers: Record<string, string[]>;
}

function mailpit(): string {
  if (MAILPIT_URL === null) {
    throw new Error("MAILPIT_URL is required for the email-step cases: the stack's Mailpit API (support/mail.ts)");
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
  const to = Array.isArray(body.To) ? body.To.filter(isRecord) : [];
  const headers: Record<string, string[]> = {};
  for (const [name, values] of Object.entries(headersBody)) {
    headers[name.toLowerCase()] = Array.isArray(values) ? values.map(String) : [String(values)];
  }
  return {
    id,
    subject: String(body.Subject ?? ''),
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
    if (Date.now() > deadline) throw new Error(`no mail to ${to} after ${MAIL_TIMEOUT_MS} ms`);
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
}

export interface MailFile {
  readonly name: string;
  readonly type: string;
  /** Its part of the mail ([`attachmentOf`]). */
  readonly part: string;
}

export interface MailWithFiles extends Mail {
  readonly files: readonly MailFile[];
}

/** The newest mails to an address other cases mail too, each with the names of its files. */
export async function newestMailsTo(request: APIRequestContext, to: string, most = 20): Promise<MailWithFiles[]> {
  const mails: MailWithFiles[] = [];
  for (const id of (await mailIdsTo(request, to)).slice(0, most)) {
    const body = await mailpitJson(request, `/api/v1/message/${encodeURIComponent(id)}`);
    const files = (Array.isArray(body.Attachments) ? body.Attachments.filter(isRecord) : []).map((file) => ({
      name: String(file.FileName ?? ''), type: String(file.ContentType ?? ''), part: String(file.PartID ?? ''),
    }));
    mails.push({ ...(await readMail(request, id)), files });
  }
  return mails;
}

/** The bytes of one file of a mail. */
export async function attachmentOf(request: APIRequestContext, mail: string, part: string): Promise<Buffer> {
  const response = await request.get(`${mailpit()}/api/v1/message/${encodeURIComponent(mail)}/part/${encodeURIComponent(part)}`, { failOnStatusCode: false });
  expect(response.status(), `part ${part} of the mail ${mail}`).toBe(200);
  return response.body();
}

/** Asserts that no mail to `to` arrives within `ms`. */
export async function expectNoMail(request: APIRequestContext, to: string, ms = 3000): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
  expect(await mailIdsTo(request, to), `no mail to ${to}`).toEqual([]);
}

// ---------------------------------------------------------------------------------------------
// Flows
// ---------------------------------------------------------------------------------------------

/** A definition whose one task `Mail` runs the email tool ([`EMAIL_TOOL`]) with `parameters` into `$.mail`. */
export function mailFlow(parameters: Record<string, unknown>, extra: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    startAt: 'Mail',
    states: { Mail: { type: 'task', tool: EMAIL_TOOL, parameters, resultPath: '$.mail', end: true, ...extra } },
  };
}
