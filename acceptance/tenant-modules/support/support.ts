/**
 * kn-support (kn-dev specs/p6/05-support-inbound.md): the module, registered by the platform admin
 * and installed by tenant A's (and tenant B's) admin, beside the stack (spec C27). Not a test file.
 *
 * The stack reaches kn-support through the module fixture's proxy (spec p4/10 C35):
 * `proxy('/kn-support', KN_SUPPORT_URL)`, as support/alerting.ts does for kn-alerting. kn-support
 * runs with `KN_MODULE_BASE_URL={MODULE_FIXTURE_ORIGIN}/kn-support` (compose/modules.yaml).
 *
 * Mail reaches a mailbox at its inbound URL, `{tenant base}/modules/kn-support/inbound/{key}`
 * (spec §1 Terms), with no token:
 *
 * - **SES** deliveries are SNS messages signed by the SNS fixture (`./sns-fixture.ts`), whose
 *   `Message` is an SES `Received` notification ([`sesReceived`]) carrying the mail inline
 *   (`content`) or naming an object this file first puts into MinIO's `ses-inbound` bucket
 *   ([`putSesObject`], the Phase 6 test overlay's MinIO, `MINIO_URL`);
 * - **HMAC** deliveries are the raw mail with the header `Inbound-Signature: t=…,v1=…`
 *   ([`hmacHeader`]: HMAC-SHA256 over `t.slug.key.body`, spec C10). The header is not a `kn-*`
 *   name, since the edge drops a client's `kn-*` headers on public routes (spec C10 says
 *   `Kn-Signature`; the module's code is the contract).
 *
 * Raw mails are files in `kn-support/fixtures/` with `{{NAME}}` placeholders ([`mail`]); the
 * shapes a file cannot hold (a part bomb, a nesting bomb, an oversize mail, many attachments) are
 * built here.
 *
 * Environment, beyond ./api.ts:
 *   KN_SUPPORT_URL  kn-support's own address (`http://localhost:${KN_DEV_SUPPORT_PORT:-8094}`), the
 *                   upstream of the fixture's `/kn-support` proxy. Every kn-support case skips
 *                   without it.
 *   MINIO_URL       the Phase 6 test overlay's MinIO as this machine reaches it
 *                   (`http://localhost:${KN_DEV_MINIO_PORT:-9000}`): the cases that put mail into
 *                   S3 skip without it.
 */
import { createHash, createHmac, randomBytes, randomUUID } from 'node:crypto';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import type { APIRequestContext } from '@playwright/test';

import type { ModuleFixture } from '../../modules/support/module-fixture.mjs';
import {
  awaitActive,
  install,
  listed,
  planAndApply,
  planAttributes,
  planOf,
  registerVersion,
  uninstallQuietly,
} from './alerting';
import { admin, call, create, isRecord, resourceOf, resourcesOf, show, until, update, type ApiResult, type Client, type Resource } from './api';
import { storedId } from '../../support/wire';
import { registerSecret } from './run-secrets';
import { snsHeaders } from './sns-fixture';
import { expect } from './test';

export const SUPPORT_ID = 'kn-support';
export const SUPPORT_PREFIX = `/${SUPPORT_ID}`;
export const MAILBOXES = 'kn_support_mailboxes';
export const EVENTS = 'kn_support_inbound_events';
export const THREADS = 'kn_support_threads';
export const MESSAGES = 'kn_support_messages';
export const COLLECTIONS = [MAILBOXES, EVENTS, THREADS, MESSAGES] as const;
/** The packaged redrive schedule (spec C19). */
export const REDRIVE_JOB = 'kn-support-redrive';
/** The three credentials (spec C20). */
export const INBOUND_HMAC = 'inbound-hmac';
export const REPLY_TOKEN = 'reply-token';
export const SES_S3 = 'ses-s3';
export const SIGNING_KEY_TYPE = 'kn-support-signing-key';
export const S3_KEY_TYPE = 'kn-support-aws-s3';
/** The bucket SES stores mail in (compose/minio.yaml, spec C27). */
export const SES_BUCKET = 'ses-inbound';
/** MinIO as kn-support reaches it on the stack's network (`KN_SUPPORT_S3_HOSTS`). */
export const S3_ENDPOINT = 'http://minio:9000';
/** The read-only key compose/minio.yaml makes for the bucket (test-only literals). */
const SES_ACCESS_KEY = 'KNSUPPORTSESTEST0001';
const SES_SECRET_KEY = 'kn-support-ses-test-only-secret-0123';
/** MinIO's root login, with which the cases put mail into the bucket (test-only literals). */
const MINIO_ROOT_USER = 'kn-dev-minio-root';
const MINIO_ROOT_PASSWORD = 'kn-dev-minio-root-test-only';
/** The event statuses that end a delivery (spec C3). */
export const FINAL = ['routed', 'duplicate', 'ignored', 'failed'] as const;

const INSTALLS = '/api/tenant-modules';

function optionalEnv(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim().replace(/\/+$/, '');
}

/** kn-support's own address (plain HTTP), or `null`: every kn-support case skips without it. */
export const supportUrl: string | null = optionalEnv('KN_SUPPORT_URL');
/** The Phase 6 test overlay's MinIO, or `null`: the S3 cases skip without it. */
export const minioUrl: string | null = optionalEnv('MINIO_URL');

/** Why the kn-support cases cannot run here, or `null` when they can. */
export function supportUnavailable(operator: Client | null): string | null {
  if (supportUrl === null) return 'KN_SUPPORT_URL is not set (spec p6/05 C27)';
  if (operator === null) return 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN: kn-support is a registered version';
  return null;
}

/** Routes kn-support's prefix to kn-support; returns the manifest URL the platform registers. */
export function proxySupport(fixture: ModuleFixture): string {
  if (supportUrl === null) throw new Error('kn-support unavailable');
  const base = fixture.proxy(SUPPORT_PREFIX, supportUrl);
  return `${base.replace(/\/$/, '')}/.well-known/kn-module.json`;
}

/** The tenant slug of `client`: the last segment of its base URL. */
export function slugOf(client: Client): string {
  const segments = new URL(client.base).pathname.split('/').filter((segment) => segment !== '');
  const slug = segments[segments.length - 1];
  if (slug === undefined) throw new Error(`${client.label}: no tenant slug in ${client.base}`);
  return slug;
}

// ---------------------------------------------------------------------------------------------
// Installs (spec C1) and credentials (spec C20)
// ---------------------------------------------------------------------------------------------

export interface TenantInstall {
  readonly client: Client;
  readonly installId: string;
  /** The tenant's credential ids, by key. */
  readonly credentials: Map<string, string>;
}

/** Deletes `client`'s credential named `name`, if any (a run that stopped early left it). */
async function dropCredentialNamed(request: APIRequestContext, client: Client, name: string): Promise<void> {
  const found = await call(request, client, 'GET', `/api/credentials?filter[name]=${encodeURIComponent(name)}`);
  if (found.status !== 200) return;
  for (const row of resourcesOf(found)) await call(request, client, 'DELETE', `/api/credentials/${row.id}`);
}

/** Creates the tenant credential `name` of `type`; asserts 201; returns its id. */
export async function createCredential(
  request: APIRequestContext,
  client: Client,
  name: string,
  type: string,
  properties: Record<string, unknown>,
  secret: Record<string, string>,
): Promise<string> {
  for (const value of Object.values(secret)) registerSecret(value);
  await dropCredentialNamed(request, client, name);
  const created = await create(request, client, '/api/credentials', 'credentials', {
    name,
    credentialType: type,
    description: `Acceptance p6/05: kn-support's ${name}`,
    properties,
    secret,
  });
  expect(created.status, `create the credential ${name}: ${show(created)}`).toBe(201);
  return resourceOf(created).id;
}

/** Replaces a credential's properties and secret; asserts 200. */
export async function updateCredential(
  request: APIRequestContext,
  client: Client,
  id: string,
  properties: Record<string, unknown>,
  secret: Record<string, string>,
): Promise<void> {
  for (const value of Object.values(secret)) registerSecret(value);
  const updated = await update(request, client, `/api/credentials/${id}`, 'credentials', id, { properties, secret });
  expect(updated.status, `update a credential: ${show(updated)}`).toBe(200);
}

/** A fresh signing key (`^[A-Za-z0-9+/=_-]{32,512}$`), registered as a run secret. */
export function signingKey(): string {
  return registerSecret(randomBytes(30).toString('base64url'));
}

/** Creates `inbound-hmac` (and `reply-token`) with `current` keys; returns their ids. */
export async function createSigningKey(request: APIRequestContext, client: Client, name: string, current: string): Promise<string> {
  return createCredential(request, client, name, SIGNING_KEY_TYPE, {}, { current });
}

/** Creates `ses-s3`: MinIO's read-only key of the bucket, at kn-support's S3 endpoint. */
export async function createS3Key(request: APIRequestContext, client: Client): Promise<string> {
  return createCredential(
    request,
    client,
    SES_S3,
    S3_KEY_TYPE,
    { accessKeyId: SES_ACCESS_KEY, region: 'us-east-1', endpoint: S3_ENDPOINT },
    { secretAccessKey: SES_SECRET_KEY },
  );
}

/**
 * Plans and applies `client`'s install of `versionId` (destructive: spec C1) and waits until it is
 * active; returns the install id and the plan's attributes (its consent).
 */
export async function installSupport(
  request: APIRequestContext,
  client: Client,
  versionId: string,
): Promise<{ installId: string; plan: Record<string, unknown> }> {
  const plan = planAttributes(await planOf(request, client, { operation: 'install', versionId }));
  const installId = await planAndApply(request, client, { operation: 'install', versionId });
  await awaitActive(request, client, installId);
  await awaitInboundRoute(request, client);
  return { installId, plan };
}

/**
 * Waits until the edge serves the install's public route (spec p4/06 C9): until then an anonymous
 * call is `401`, never a wait. An unknown key is the module's own `404` (spec C7) once it is served.
 */
export async function awaitInboundRoute(request: APIRequestContext, client: Client): Promise<void> {
  const probe = await until(
    () => postInbound(request, client.base, 'route-probe', 'probe', { 'Content-Type': 'text/plain' }),
    (answer) => answer.status === 404,
    30_000,
  );
  expect(probe.status, `${client.label}: the inbound route is served: ${probe.text}`).toBe(404);
}

/** Registers kn-support's version as the platform admin; returns its id. */
export function registerSupport(request: APIRequestContext, operator: Client, fixture: ModuleFixture): Promise<string> {
  return registerVersion(request, operator, proxySupport(fixture));
}

/**
 * Cleanup: deletes the install's credentials first (while one exists, the uninstall plan refuses
 * for its type, spec p4/03 C18), then uninstalls with `removeData`. Any outcome is accepted.
 */
export async function removeSupport(request: APIRequestContext, made: TenantInstall | null): Promise<void> {
  if (made === null) return;
  for (const id of made.credentials.values()) await call(request, made.client, 'DELETE', `/api/credentials/${id}`);
  await uninstallQuietly(request, made.client, made.installId, true);
}

/** Re-exported so the specs import one helper file. */
export { install };

// ---------------------------------------------------------------------------------------------
// Install settings (spec C24)
// ---------------------------------------------------------------------------------------------

/** Replaces the install's settings and waits until its notices settled; asserts 200. */
export async function setSettings(request: APIRequestContext, client: Client, installId: string, settings: Record<string, unknown>): Promise<void> {
  const patched = await call(request, client, 'PATCH', `${INSTALLS}/${installId}`, {
    data: { type: 'tenant-modules', id: installId, attributes: { settings } },
  });
  expect(patched.status, show(patched)).toBe(200);
  await awaitActive(request, client, installId);
}

// ---------------------------------------------------------------------------------------------
// Mailboxes (spec C2)
// ---------------------------------------------------------------------------------------------

/** A mailbox key no other case or run uses (`^[a-z0-9][a-z0-9-]{0,62}$`). */
export function mailboxKey(prefix = 'mb'): string {
  return `${prefix}-${Date.now().toString(36)}${randomBytes(3).toString('hex')}`;
}

/** An address no other case or run uses, on `example.com`. */
export function freshAddress(local = 'support'): string {
  return `${local}-${randomBytes(5).toString('hex')}@example.com`;
}

/** `POST /api/kn_support_mailboxes`; asserts nothing. */
export function postMailbox(request: APIRequestContext, client: Client, attributes: Record<string, unknown>): Promise<ApiResult> {
  return create(request, client, `/api/${MAILBOXES}`, MAILBOXES, attributes);
}

export interface MailboxInput {
  readonly provider: 'ses' | 'hmac';
  readonly key?: string;
  readonly address?: string;
  readonly sesTopicArn?: string;
  readonly extra?: Record<string, unknown>;
}

/** A fresh mailbox `client` creates; asserts 201. An `ses` mailbox's bucket is `ses-inbound`. */
export async function newMailbox(request: APIRequestContext, client: Client, input: MailboxInput): Promise<Resource> {
  const key = input.key ?? mailboxKey();
  const attributes: Record<string, unknown> = {
    name: `Acceptance ${key}`,
    key,
    address: input.address ?? freshAddress(),
    provider: input.provider,
    ...(input.provider === 'ses' ? { sesTopicArn: input.sesTopicArn, sesBucket: SES_BUCKET } : {}),
    ...input.extra,
  };
  const created = await postMailbox(request, client, attributes);
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created);
}

/** Patches a mailbox's attributes; asserts 200. */
export async function patchMailbox(request: APIRequestContext, client: Client, id: string, attributes: Record<string, unknown>): Promise<void> {
  const patched = await update(request, client, `/api/${MAILBOXES}/${id}`, MAILBOXES, id, attributes);
  expect(patched.status, show(patched)).toBe(200);
}

// ---------------------------------------------------------------------------------------------
// Raw mail (spec §6: files in kn-support/fixtures/)
// ---------------------------------------------------------------------------------------------

const FIXTURES = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'kn-support', 'fixtures');

/** What a fixture's placeholders take; each has a fresh default. */
export interface MailInput {
  readonly from?: string;
  readonly fromName?: string;
  readonly to?: string;
  readonly subject?: string;
  readonly messageId?: string;
  readonly body?: string;
  /** Extra header lines, each ending in a newline (`plain.eml`, `with-attachment.eml`). */
  readonly headers?: string;
}

/** A `Message-ID` no other case or run uses (without angle brackets). */
export function freshMessageId(): string {
  return `${randomUUID()}@acc.example.net`;
}

/**
 * The fixture `name` with its `{{…}}` placeholders filled, as bytes. The file is read as Latin-1,
 * so an 8-bit fixture keeps its bytes; the values are ASCII.
 */
export function mail(name: string, input: MailInput = {}): Buffer {
  const values: Record<string, string> = {
    FROM: input.from ?? freshAddress('customer'),
    FROM_NAME: input.fromName ?? 'Acceptance Customer',
    TO: input.to ?? 'support@example.com',
    SUBJECT: input.subject ?? `Question ${randomBytes(4).toString('hex')}`,
    MESSAGE_ID: input.messageId ?? freshMessageId(),
    BODY: input.body ?? `Hello, this is message ${randomBytes(6).toString('hex')}.`,
    HEADERS: input.headers ?? '',
  };
  const text = readFileSync(path.join(FIXTURES, name), 'latin1').replace(/\{\{([A-Z_]+)\}\}/g, (whole, key: string) => {
    const value = values[key];
    if (value === undefined) throw new Error(`fixture ${name}: unknown placeholder ${whole}`);
    return value;
  });
  return Buffer.from(text, 'latin1');
}

/** A PNG's signature and a minimal IHDR: kn-files sniffs it as `image/png` (spec p6/04 C10). */
export function png(extra = 64): Buffer {
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    Buffer.from('0000000d49484452000000010000000108060000001f15c489', 'hex'),
    randomBytes(extra),
  ]);
}

function headerBlock(input: MailInput, contentType: string): string {
  return [
    `From: ${input.fromName ?? 'Acceptance Customer'} <${input.from ?? freshAddress('customer')}>`,
    `To: ${input.to ?? 'support@example.com'}`,
    `Subject: ${input.subject ?? `Generated ${randomBytes(4).toString('hex')}`}`,
    `Message-ID: <${input.messageId ?? freshMessageId()}>`,
    'MIME-Version: 1.0',
    `Content-Type: ${contentType}`,
    '',
    '',
  ].join('\n');
}

/** A mail with a text body and `attachments` (each a PNG of the given size), in order. */
export function mailWithAttachments(sizes: readonly number[], input: MailInput = {}): Buffer {
  const boundary = `b-${randomBytes(6).toString('hex')}`;
  const parts = [`--${boundary}\nContent-Type: text/plain; charset=utf-8\n\n${input.body ?? 'A mail with attachments.'}\n`];
  sizes.forEach((size, index) => {
    const bytes = png(Math.max(0, size - 33));
    parts.push(
      `--${boundary}\nContent-Type: image/png; name="part-${index}.png"\nContent-Disposition: attachment; filename="part-${index}.png"\nContent-Transfer-Encoding: base64\n\n${bytes.toString('base64').replace(/(.{76})/g, '$1\n')}\n`,
    );
  });
  return Buffer.from(`${headerBlock(input, `multipart/mixed; boundary="${boundary}"`)}${parts.join('')}--${boundary}--\n`);
}

/** A mail of `parts` + 1 text parts in one multipart (spec C12: more than 1000 is too complex). */
export function partBomb(parts: number, input: MailInput = {}): Buffer {
  const boundary = `b-${randomBytes(6).toString('hex')}`;
  let body = '';
  for (let index = 0; index <= parts; index++) body += `--${boundary}\nContent-Type: text/plain\n\np${index}\n`;
  return Buffer.from(`${headerBlock(input, `multipart/mixed; boundary="${boundary}"`)}${body}--${boundary}--\n`);
}

/** A mail whose multiparts nest `depth` levels deep (spec C12: more than 20 is too complex). */
export function nestingBomb(depth: number, input: MailInput = {}): Buffer {
  let inner = 'Content-Type: text/plain\n\nthe innermost part\n';
  for (let level = depth; level >= 1; level--) {
    const boundary = `n${level}-${randomBytes(3).toString('hex')}`;
    inner = `Content-Type: multipart/mixed; boundary="${boundary}"\n\n--${boundary}\n${inner}--${boundary}--\n`;
  }
  const [first, ...rest] = inner.split('\n\n');
  const contentType = first.replace(/^Content-Type: /, '');
  return Buffer.from(`${headerBlock(input, contentType)}${rest.join('\n\n')}`);
}

/** A text mail of at least `bytes` bytes. */
export function largeMail(bytes: number, input: MailInput = {}): Buffer {
  const line = `${'x'.repeat(70)}\n`;
  const body = line.repeat(Math.ceil(bytes / line.length));
  return Buffer.from(`${headerBlock(input, 'text/plain; charset=utf-8')}${body}`);
}

// ---------------------------------------------------------------------------------------------
// HMAC deliveries (spec C10)
// ---------------------------------------------------------------------------------------------

/** The inbound path below a tenant's base (spec §1 Terms). */
export function inboundPath(key: string): string {
  return `/modules/${SUPPORT_ID}/inbound/${key}`;
}

/** `Inbound-Signature: t=<t>,v1=<hex HMAC-SHA256(secret, t.slug.key.body)>`. */
export function hmacHeader(secret: string, slug: string, key: string, body: Buffer, t = Math.floor(Date.now() / 1000)): string {
  const mac = createHmac('sha256', Buffer.from(secret, 'utf8'));
  mac.update(`${t}.${slug}.${key}.`);
  mac.update(body);
  return `t=${t},v1=${mac.digest('hex')}`;
}

export interface Answer {
  readonly status: number;
  readonly text: string;
}

/** POSTs `body` to `base`'s inbound URL for `key` with no token; asserts nothing. */
export async function postInbound(
  request: APIRequestContext,
  base: string,
  key: string,
  body: Buffer | string,
  headers: Record<string, string>,
): Promise<Answer> {
  const response = await request.fetch(`${base}${inboundPath(key)}`, {
    method: 'POST',
    headers,
    data: typeof body === 'string' ? Buffer.from(body, 'utf8') : body,
    failOnStatusCode: false,
    maxRedirects: 0,
  });
  return { status: response.status(), text: await response.text() };
}

/** An HMAC delivery of `body` to `client`'s mailbox `key`, signed with `secret` (or `header`). */
export function postHmac(
  request: APIRequestContext,
  client: Client,
  key: string,
  body: Buffer,
  secret: string,
  options: { header?: string | null; slug?: string; signedKey?: string; t?: number } = {},
): Promise<Answer> {
  const header =
    options.header === undefined
      ? hmacHeader(secret, options.slug ?? slugOf(client), options.signedKey ?? key, body, options.t)
      : options.header;
  const headers: Record<string, string> = { 'Content-Type': 'message/rfc822' };
  if (header !== null) headers['Inbound-Signature'] = header;
  return postInbound(request, client.base, key, body, headers);
}

/** The ledger id of an HMAC body: `sha256:<hex>` (spec C3). */
export function hmacEventId(body: Buffer): string {
  return `sha256:${createHash('sha256').update(body).digest('hex')}`;
}

// ---------------------------------------------------------------------------------------------
// SES deliveries (spec C8, C9)
// ---------------------------------------------------------------------------------------------

export interface Verdicts {
  readonly spf?: string;
  readonly dkim?: string;
  readonly dmarc?: string;
  readonly spam?: string;
  readonly virus?: string;
  readonly dmarcPolicy?: string;
}

export const ALL_PASS: Verdicts = { spf: 'PASS', dkim: 'PASS', dmarc: 'PASS', spam: 'PASS', virus: 'PASS' };

export interface ReceivedInput {
  /** The raw mail, sent inline (`content`, base64 as SES's SNS action encodes it). */
  readonly content?: Buffer;
  /** Or the S3 action's bucket and key. */
  readonly s3?: { readonly bucket: string; readonly key: string };
  readonly recipients?: readonly string[];
  readonly verdicts?: Verdicts;
}

/** An SES `Received` notification (the `Message` of an SNS notification). */
export function sesReceived(input: ReceivedInput): string {
  const verdicts = input.verdicts ?? ALL_PASS;
  const status = (value: string | undefined) => (value === undefined ? undefined : { status: value });
  const receipt: Record<string, unknown> = {
    timestamp: new Date().toISOString(),
    processingTimeMillis: 12,
    recipients: [...(input.recipients ?? ['support@example.com'])],
    spfVerdict: status(verdicts.spf),
    dkimVerdict: status(verdicts.dkim),
    spamVerdict: status(verdicts.spam),
    virusVerdict: status(verdicts.virus),
    dmarcVerdict: status(verdicts.dmarc),
    ...(verdicts.dmarcPolicy === undefined ? {} : { dmarcPolicy: verdicts.dmarcPolicy }),
    action:
      input.s3 === undefined
        ? { type: 'SNS', topicArn: 'arn:aws:sns:eu-west-1:000000000000:ses-action', encoding: 'BASE64' }
        : { type: 'S3', topicArn: 'arn:aws:sns:eu-west-1:000000000000:ses-action', bucketName: input.s3.bucket, objectKey: input.s3.key },
  };
  const message: Record<string, unknown> = {
    notificationType: 'Received',
    mail: {
      timestamp: new Date().toISOString(),
      source: 'sender@example.net',
      messageId: randomUUID(),
      destination: [...(input.recipients ?? ['support@example.com'])],
    },
    receipt,
  };
  if (input.content !== undefined) message.content = input.content.toString('base64');
  return JSON.stringify(message);
}

/** SES's setup notification, sent when a receipt rule's topic is first set (spec R7). */
export function sesSetupNotification(): string {
  return JSON.stringify({
    notificationType: 'AmazonSnsSubscriptionSucceeded',
    message: 'You have successfully subscribed your Amazon SNS topic to receive notifications from Amazon SES.',
  });
}

/** POSTs a signed SNS `envelope` to `client`'s mailbox `key` as SNS does. */
export function postSns(request: APIRequestContext, client: Client, key: string, envelope: Record<string, string>): Promise<Answer> {
  return postInbound(request, client.base, key, JSON.stringify(envelope), snsHeaders(envelope));
}

// ---------------------------------------------------------------------------------------------
// MinIO: the mail SES's S3 action stored (spec C9, C27)
// ---------------------------------------------------------------------------------------------

function sha256Hex(data: Buffer | string): string {
  return createHash('sha256').update(data).digest('hex');
}

function hmacBytes(key: Buffer | string, data: string): Buffer {
  return createHmac('sha256', key).update(data, 'utf8').digest();
}

/** An S3 object key no other case or run uses: `inbound/<random>`. */
export function objectKey(): string {
  return `inbound/${randomUUID()}`;
}

/**
 * PUTs `body` at `ses-inbound/<key>` in MinIO with the root login (SigV4, path style), as SES's S3
 * action would; asserts 200. `key` holds only unreserved characters and `/`.
 */
export async function putSesObject(request: APIRequestContext, key: string, body: Buffer): Promise<void> {
  if (minioUrl === null) throw new Error('MINIO_URL is required for the S3 cases');
  const url = new URL(`${minioUrl}/${SES_BUCKET}/${key}`);
  const amzDate = new Date().toISOString().replace(/[-:]/g, '').replace(/\.\d{3}/, '');
  const date = amzDate.slice(0, 8);
  const region = 'us-east-1';
  const payload = sha256Hex(body);
  const signedHeaders = 'host;x-amz-content-sha256;x-amz-date';
  const canonical = [
    'PUT',
    url.pathname,
    '',
    `host:${url.host}\nx-amz-content-sha256:${payload}\nx-amz-date:${amzDate}\n`,
    signedHeaders,
    payload,
  ].join('\n');
  const scope = `${date}/${region}/s3/aws4_request`;
  const toSign = ['AWS4-HMAC-SHA256', amzDate, scope, sha256Hex(canonical)].join('\n');
  const signingKey = hmacBytes(hmacBytes(hmacBytes(hmacBytes(`AWS4${MINIO_ROOT_PASSWORD}`, date), region), 's3'), 'aws4_request');
  const signature = createHmac('sha256', signingKey).update(toSign, 'utf8').digest('hex');
  const response = await request.fetch(url.toString(), {
    method: 'PUT',
    headers: {
      'x-amz-date': amzDate,
      'x-amz-content-sha256': payload,
      Authorization: `AWS4-HMAC-SHA256 Credential=${MINIO_ROOT_USER}/${scope}, SignedHeaders=${signedHeaders}, Signature=${signature}`,
    },
    data: body,
    failOnStatusCode: false,
  });
  expect(response.status(), `PUT ${SES_BUCKET}/${key}: ${await response.text()}`).toBe(200);
}

// ---------------------------------------------------------------------------------------------
// The ledger, threads and messages (spec C3–C5)
// ---------------------------------------------------------------------------------------------

/** The id a resource's to-one relationship names, or null. */
export function relatedId(resource: Resource, name: string): string | null {
  const related = resource.relationships?.[name];
  const data = isRecord(related) ? related.data : null;
  return isRecord(data) && typeof data.id === 'string' ? data.id : null;
}

/** The events of `mailbox`, as `client` lists them. */
export function eventsOf(request: APIRequestContext, mailbox: string, client: Client = admin): Promise<Resource[]> {
  return listed(request, client, EVENTS, `filter[mailbox][eq]=${mailbox}`);
}

/** The threads of `mailbox`. */
export function threadsOf(request: APIRequestContext, mailbox: string, client: Client = admin): Promise<Resource[]> {
  return listed(request, client, THREADS, `filter[mailbox][eq]=${mailbox}`);
}

/** The messages of `thread`. */
export function messagesOf(request: APIRequestContext, thread: string, client: Client = admin): Promise<Resource[]> {
  return listed(request, client, MESSAGES, `filter[thread][eq]=${thread}`);
}

/** The messages of `mailbox`. */
export function mailboxMessages(request: APIRequestContext, mailbox: string, client: Client = admin): Promise<Resource[]> {
  return listed(request, client, MESSAGES, `filter[mailbox][eq]=${mailbox}`);
}

/** One record as `client` reads it; asserts 200. */
export async function record(request: APIRequestContext, collection: string, id: string, client: Client = admin): Promise<Resource> {
  const read = await call(request, client, 'GET', `/api/${collection}/${id}`);
  expect(read.status, show(read)).toBe(200);
  return resourceOf(read);
}

/** The event of `mailbox` whose `providerEventId` is `eventId`, once it is final; asserts it exists. */
export async function finalEvent(
  request: APIRequestContext,
  mailbox: string,
  eventId: string,
  client: Client = admin,
  timeoutMs = 30_000,
): Promise<Resource> {
  const found = await until(
    async () => (await eventsOf(request, mailbox, client)).find((event) => event.attributes.providerEventId === eventId) ?? null,
    (event) => event !== null && (FINAL as readonly unknown[]).includes(event.attributes.status),
    timeoutMs,
  );
  expect(found, `an event ${eventId} of mailbox ${mailbox}`).not.toBeNull();
  const event = found as Resource;
  expect(FINAL as readonly unknown[], JSON.stringify(event.attributes)).toContain(event.attributes.status);
  return event;
}

/** The message a routed event names; asserts the event is `routed`. */
export async function routedMessage(request: APIRequestContext, event: Resource, client: Client = admin): Promise<Resource> {
  expect(event.attributes.status, JSON.stringify(event.attributes)).toBe('routed');
  const message = relatedId(event, 'message');
  expect(message, `the routed event names its message: ${JSON.stringify(event)}`).not.toBeNull();
  return record(request, MESSAGES, message as string, client);
}

/** The thread a message belongs to. */
export async function threadOf(request: APIRequestContext, message: Resource, client: Client = admin): Promise<Resource> {
  const thread = relatedId(message, 'thread');
  expect(thread, `the message names its thread: ${JSON.stringify(message)}`).not.toBeNull();
  return record(request, THREADS, thread as string, client);
}

/** Asserts `answer` is `status`, then reads the final event `eventId` of `mailbox`. */
export async function delivered(
  request: APIRequestContext,
  answer: Answer,
  mailbox: string,
  eventId: string,
  status = 200,
): Promise<Resource> {
  expect(answer.status, answer.text).toBe(status);
  return finalEvent(request, mailbox, eventId);
}

/** Posts an HMAC mail and returns its routed message and thread. */
export async function hmacMail(
  request: APIRequestContext,
  client: Client,
  mailbox: Resource,
  body: Buffer,
  secret: string,
): Promise<{ event: Resource; message: Resource; thread: Resource }> {
  const key = String(mailbox.attributes.key);
  const answer = await postHmac(request, client, key, body, secret);
  expect(answer.status, answer.text).toBe(200);
  const event = await finalEvent(request, mailbox.id, hmacEventId(body), client);
  const message = await routedMessage(request, event, client);
  return { event, message, thread: await threadOf(request, message, client) };
}

// ---------------------------------------------------------------------------------------------
// kn-files attachments (spec C14; spec p6/04)
// ---------------------------------------------------------------------------------------------

export const ATTACHMENTS = '/modules/kn-files/attachments';

/** `GET /modules/kn-files/attachments` of one record as `client`; asserts nothing. */
export function attachmentsAnswer(request: APIRequestContext, client: Client, collection: string, recordId: string): Promise<ApiResult> {
  const query = `filter[collection]=${encodeURIComponent(collection)}&filter[record]=${encodeURIComponent(recordId)}`;
  return call(request, client, 'GET', `${ATTACHMENTS}?${query}`);
}

/** The attachments of one record as `client` lists them; asserts 200. */
export async function attachmentsOf(request: APIRequestContext, collection: string, recordId: string, client: Client = admin): Promise<Resource[]> {
  const listedAnswer = await attachmentsAnswer(request, client, collection, recordId);
  expect(listedAnswer.status, show(listedAnswer)).toBe(200);
  return resourcesOf(listedAnswer);
}

// ---------------------------------------------------------------------------------------------
// The redrive job (spec C19; spec p3/01 C8)
// ---------------------------------------------------------------------------------------------

const FINAL_JOB_STATUSES = ['SUCCEEDED', 'FAILED', 'SKIPPED', 'TIMED_OUT', 'CANCELLED'];

/** The packaged schedule `name` (`kn-support-redrive`, `kn-support-sla`, `kn-support-auto-reply`). */
export async function scheduleOf(request: APIRequestContext, name: string, client: Client = admin): Promise<Resource> {
  const found = await call(request, client, 'GET', `/api/scheduled-jobs?filter[name][eq]=${name}`);
  expect(found.status, show(found)).toBe(200);
  const schedule = resourcesOf(found)[0];
  expect(schedule, `the packaged schedule ${name}`).toBeDefined();
  return schedule;
}

/** Pauses or resumes a packaged schedule (the tenant may, spec p4/04 C16); asserts 200. */
export async function setScheduleActive(request: APIRequestContext, name: string, active: boolean, client: Client = admin): Promise<void> {
  const schedule = await scheduleOf(request, name, client);
  const patched = await call(request, client, 'PATCH', `/api/scheduled-jobs/${schedule.id}`, {
    data: { type: 'scheduled-jobs', id: schedule.id, attributes: { active } },
  });
  expect(patched.status, show(patched)).toBe(200);
}

/** Runs the packaged schedule `name` now (a paused one runs too) and waits until the run is final; returns it. */
export async function runJob(request: APIRequestContext, name: string, client: Client = admin): Promise<Resource> {
  const schedule = await scheduleOf(request, name, client);
  const queued = await until(
    () => create(request, client, '/api/job-runs', 'job-runs', {}, { scheduledJob: { data: { type: 'scheduled-jobs', id: schedule.id } } }),
    // The scheduled run may be going (`overlap: skip`).
    (result) => result.status !== 409,
    150_000,
  );
  expect(queued.status, show(queued)).toBe(201);
  const runId = resourceOf(queued).id;
  const final = await until(
    () => call(request, client, 'GET', `/api/job-runs/${runId}`),
    (result) => result.status === 200 && FINAL_JOB_STATUSES.includes(String(resourceOf(result).attributes.status)),
    150_000,
  );
  expect(final.status, show(final)).toBe(200);
  const run = resourceOf(final);
  expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
  return run;
}

/** Runs the packaged `kn-support-redrive` now and waits until the run is final; returns it. */
export function runRedrive(request: APIRequestContext, client: Client = admin): Promise<Resource> {
  return runJob(request, REDRIVE_JOB, client);
}

// ---------------------------------------------------------------------------------------------
// The reply token (spec C15)
// ---------------------------------------------------------------------------------------------

const CROCKFORD = '0123456789abcdefghjkmnpqrstvwxyz';

function base32(value: bigint, chars: number): string {
  let out = '';
  for (let index = chars - 1; index >= 0; index--) {
    const shift = BigInt(5 * index);
    out += CROCKFORD[Number((value >> shift) & 31n)];
  }
  return out;
}

/**
 * The reply address `<local>+r<thread><tag>@<domain>` slice 06 will mint (spec C15): the thread's
 * UUID in 26 Crockford base32 characters, then the first 64 bits of
 * `HMAC-SHA256(key, "kn-support/reply/v1\n" + tenantId + "\n" + threadId)` in 13.
 */
export function replyAddress(local: string, domain: string, key: string, tenantWireId: string, threadWireId: string): string {
  const tenantId = storedId('tnt', tenantWireId);
  const threadId = storedId('sth', threadWireId);
  const mac = createHmac('sha256', Buffer.from(key, 'utf8')).update(`kn-support/reply/v1\n${tenantId.toLowerCase()}\n${threadId.toLowerCase()}`).digest();
  const thread = BigInt(`0x${threadId.replace(/-/g, '')}`);
  const tag = mac.readBigUInt64BE(0);
  return `${local}+r${base32(thread, 26)}${base32(tag, 13)}@${domain}`;
}

/** The caller's tenant id (`GET /api/me`, its `tenant` relationship): the reply token's input (C15). */
export async function tenantIdOf(request: APIRequestContext, client: Client): Promise<string> {
  const me = await call(request, client, 'GET', '/api/me');
  expect(me.status, show(me)).toBe(200);
  const id = relatedId(resourceOf(me), 'tenant');
  expect(id, `the caller names its tenant: ${show(me)}`).not.toBeNull();
  return id as string;
}

// ---------------------------------------------------------------------------------------------
// Callers (spec C21: the grants a tenant makes)
// ---------------------------------------------------------------------------------------------

export const READ = { canRead: true } as const;
export const ALL = { canCreate: true, canRead: true, canEdit: true, canDelete: true } as const;

/** The agents' grants (spec C21): read on mailboxes, threads and messages. */
export const AGENT_GRANTS = { [MAILBOXES]: READ, [THREADS]: READ, [MESSAGES]: READ };

// ---------------------------------------------------------------------------------------------
// The console's direct actions (kn-dev specs/p6/06-support-console.md C5–C11)
// ---------------------------------------------------------------------------------------------

/** The agent's and the manager's module permissions (p6/06 C5). */
export const AGENT_PERMISSION = 'KN_SUPPORT__AGENT';
export const MANAGER_PERMISSION = 'KN_SUPPORT__MANAGER';

/** The four direct actions (p6/06 C6–C11), as `module-action-calls` names them. */
export const CLAIM = `${SUPPORT_ID}.claim`;
export const ASSIGN = `${SUPPORT_ID}.assign`;
export const SET_STATUS = `${SUPPORT_ID}.set-status`;
export const REPLY = `${SUPPORT_ID}.reply`;
export const ACTIONS = [CLAIM, ASSIGN, SET_STATUS, REPLY] as const;

/** The packaged reply template (p6/06 C14). */
export const REPLY_TEMPLATE = 'kn_support.reply';

/** What one action call answered: its HTTP answer, and on `201` its outcome. */
export interface ActionAnswer {
  readonly result: ApiResult;
  readonly outcome: 'output' | 'error' | null;
  readonly output: Record<string, unknown>;
  /** The error's `name` on `outcome: error`, else null. */
  readonly error: string | null;
}

/**
 * `POST /api/module-action-calls` (spec p5/16 C4) of `action` on thread `thread` as `client`;
 * asserts nothing. `record` may name another collection, for the refusal cases.
 */
export async function actionCall(
  request: APIRequestContext,
  client: Client,
  action: string,
  thread: string | null,
  parameters: Record<string, unknown> = {},
  options: { idempotencyKey?: string; collection?: string } = {},
): Promise<ActionAnswer> {
  const attributes: Record<string, unknown> = { action, parameters };
  if (options.idempotencyKey !== undefined) attributes.idempotencyKey = options.idempotencyKey;
  const data: Record<string, unknown> = { type: 'module-action-calls', attributes };
  if (thread !== null) data.relationships = { record: { data: { type: options.collection ?? THREADS, id: thread } } };
  const result = await call(request, client, 'POST', '/api/module-action-calls', { data });
  if (result.status !== 201) return { result, outcome: null, output: {}, error: null };
  const answered = resourceOf(result).attributes;
  const output = isRecord(answered.output) ? answered.output : {};
  const error = isRecord(answered.error) && typeof answered.error.name === 'string' ? answered.error.name : null;
  const outcome = answered.outcome === 'output' || answered.outcome === 'error' ? answered.outcome : null;
  return { result, outcome, output, error };
}

/** Asserts `answer` is `201` with `outcome: output`; returns the output. */
export function expectOutput(answer: ActionAnswer): Record<string, unknown> {
  expect(answer.result.status, show(answer.result)).toBe(201);
  expect(answer.outcome, show(answer.result)).toBe('output');
  return answer.output;
}

/** Asserts `answer` is `201` with `outcome: error` named `name`. */
export function expectActionError(answer: ActionAnswer, name: string): void {
  expect(answer.result.status, show(answer.result)).toBe(201);
  expect(answer.outcome, show(answer.result)).toBe('error');
  expect(answer.error, show(answer.result)).toBe(name);
}

/** The outbound messages of `thread`, oldest first. */
export async function outboundOf(request: APIRequestContext, thread: string, client: Client = admin): Promise<Resource[]> {
  return listed(request, client, MESSAGES, `filter[thread][eq]=${thread}&filter[direction][eq]=outbound&sort=createdAt`);
}

/** Adds a suppression of `address` with `reason` (spec p5/13 C1); asserts 201; returns its id. */
export async function suppressAs(request: APIRequestContext, address: string, reason: 'BOUNCE' | 'UNSUBSCRIBE'): Promise<string> {
  const created = await create(request, admin, '/api/email-suppressions', 'email-suppressions', { address: address.toLowerCase(), reason });
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created).id;
}

// ---------------------------------------------------------------------------------------------
// SLAs, escalation and auto-reply (kn-dev specs/p6/07-support-sla-auto-reply.md C3–C15)
// ---------------------------------------------------------------------------------------------

export const ESCALATION_CONTACTS = 'kn_support_escalation_contacts';
export const ESCALATIONS = 'kn_support_escalations';
export const ESCALATION_DELIVERIES = 'kn_support_escalation_deliveries';
export const REPLY_TEMPLATES = 'kn_support_reply_templates';
export const AUTO_REPLY_DECISIONS = 'kn_support_auto_reply_decisions';

/** The packaged schedules of the two jobs (p6/07 C9, C12). */
export const SLA_JOB = 'kn-support-sla';
export const AUTO_REPLY_JOB = 'kn-support-auto-reply';

/** Every row of `collection` the admin lists with `query`. */
export function listedRows(request: APIRequestContext, collection: string, query = '', client: Client = admin): Promise<Resource[]> {
  return listed(request, client, collection, query);
}
