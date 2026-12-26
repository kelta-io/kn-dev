/**
 * kn-campaigns (kn-dev specs/p6/08-campaigns.md): the module, registered by the platform admin and
 * installed by tenant A's (and tenant B's) admin, beside the stack (spec C23). Not a test file.
 *
 * The stack reaches kn-campaigns through the module fixture's proxy (spec p4/10 C35):
 * `proxy('/kn-campaigns', KN_CAMPAIGNS_URL)`, as support/support.ts does for kn-support.
 * kn-campaigns runs with `KN_MODULE_BASE_URL={MODULE_FIXTURE_ORIGIN}/kn-campaigns`.
 *
 * Each case mails the records of a scratch collection (`email`, `firstName`, `lang`), with a bulk
 * message template whose variables are field names (spec C11, C13), and reads the mail in Mailpit.
 * The packaged schedule `kn-campaigns-run` is paused for the run; a case starts job runs itself.
 *
 * Environment, beyond ./api.ts:
 *   KN_CAMPAIGNS_URL  kn-campaigns' own address (`http://localhost:${KN_DEV_CAMPAIGNS_PORT:-8096}`),
 *                     the upstream of the fixture's `/kn-campaigns` proxy. Every case skips without it.
 */
import { withCollectionPrefix } from '../../support/wire';
import { randomBytes } from 'node:crypto';

import type { APIRequestContext } from '@playwright/test';

import type { ModuleFixture } from '../../modules/support/module-fixture.mjs';
import { TEMPLATES, awaitActive, listed, planAndApply, planAttributes, planOf, registerVersion, uninstallQuietly } from './alerting';
import { admin, call, create, resourceOf, resourcesOf, show, uniqueName, until, type Client, type Resource } from './api';
import { actionCall, record, runJob, type ActionAnswer } from './support';
import { expect } from './test';

function optionalEnv(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim().replace(/\/+$/, '');
}

export const CAMPAIGNS_ID = 'kn-campaigns';
export const CAMPAIGNS_PREFIX = `/${CAMPAIGNS_ID}`;
export const CAMPAIGNS = 'kn_campaigns_campaigns';
export const SENDS = 'kn_campaigns_sends';
export const RECIPIENTS = 'kn_campaigns_recipients';
export const RUN_JOB = 'kn-campaigns-run';
export const SEND_PERMISSION = 'KN_CAMPAIGNS__SEND';
export const QUOTA_KEY = 'kn-campaigns.quota.emails-per-day';

export const SEND = `${CAMPAIGNS_ID}.send`;
export const TEST_SEND = `${CAMPAIGNS_ID}.test-send`;
export const CANCEL = `${CAMPAIGNS_ID}.cancel`;
export const REFRESH = `${CAMPAIGNS_ID}.refresh`;
export const ACTIONS = [SEND, TEST_SEND, CANCEL, REFRESH] as const;

/** A send's states once it is no longer active (spec C3). */
export const FINAL_SEND = ['sent', 'cancelled', 'failed'] as const;

/** kn-campaigns' own address (plain HTTP), or `null`: every kn-campaigns case skips without it. */
export const campaignsUrl: string | null = optionalEnv('KN_CAMPAIGNS_URL');

/** Why the kn-campaigns cases cannot run here, or `null` when they can. */
export function campaignsUnavailable(operator: Client | null): string | null {
  if (campaignsUrl === null) return 'KN_CAMPAIGNS_URL is not set (spec p6/08 C23)';
  if (operator === null) return 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN: kn-campaigns is a registered version';
  return null;
}

/** Routes kn-campaigns' prefix to kn-campaigns; returns the manifest URL the platform registers. */
export function proxyCampaigns(fixture: ModuleFixture): string {
  if (campaignsUrl === null) throw new Error('kn-campaigns unavailable');
  const base = fixture.proxy(CAMPAIGNS_PREFIX, campaignsUrl);
  return `${base.replace(/\/$/, '')}/.well-known/kn-module.json`;
}

/** Registers kn-campaigns' version as the platform admin; returns its id. */
export function registerCampaigns(request: APIRequestContext, operator: Client, fixture: ModuleFixture): Promise<string> {
  return registerVersion(request, operator, proxyCampaigns(fixture));
}

/** Plans and applies `client`'s install of `versionId` (destructive: spec C1); returns the install id and the consent. */
export async function installCampaigns(
  request: APIRequestContext,
  client: Client,
  versionId: string,
): Promise<{ installId: string; plan: Record<string, unknown> }> {
  const plan = planAttributes(await planOf(request, client, { operation: 'install', versionId }));
  const installId = await planAndApply(request, client, { operation: 'install', versionId });
  await awaitActive(request, client, installId);
  return { installId, plan };
}

/** Cleanup: uninstalls with `removeData`; any outcome is accepted. */
export async function removeCampaigns(request: APIRequestContext, client: Client, installId: string | null): Promise<void> {
  await uninstallQuietly(request, client, installId, true);
}

// ---------------------------------------------------------------------------------------------
// The audience: a scratch collection and its records
// ---------------------------------------------------------------------------------------------

export interface Audience {
  readonly id: string;
  readonly name: string;
}

/** A tenant data collection with `email` (EMAIL), `firstName` and `lang` (STRING); waits until it serves records. */
export async function audienceCollection(request: APIRequestContext, client: Client = admin): Promise<Audience> {
  const name = uniqueName('acc_p608');
  const created = await withCollectionPrefix(name, (idPrefix) => create(request, client, '/api/collections', 'collections', { name, displayName: `Acc ${name}`, idPrefix }));
  expect(created.status, show(created)).toBe(201);
  const id = resourceOf(created).id;
  for (const [field, type] of [
    ['email', 'STRING'],
    ['firstName', 'STRING'],
    ['lang', 'STRING'],
  ] as const) {
    const added = await create(
      request,
      client,
      '/api/fields',
      'fields',
      { name: field, displayName: field, fieldType: type },
      { collectionId: { data: { type: 'collections', id } } },
    );
    expect(added.status, show(added)).toBe(201);
  }
  const ready = await until(() => call(request, client, 'GET', `/api/${name}?page[size]=1`), (result) => result.status === 200, 60_000);
  expect(ready.status, show(ready)).toBe(200);
  return { id, name };
}

/** Deletes the scratch collection; any status is accepted (cleanup). */
export async function dropAudience(request: APIRequestContext, audience: Audience | null, client: Client = admin): Promise<void> {
  if (audience !== null) await call(request, client, 'DELETE', `/api/collections/${audience.id}?confirmDestructive=true`);
}

/** Adds one record to the audience; returns it. */
export async function person(request: APIRequestContext, audience: Audience, attributes: Record<string, unknown>): Promise<Resource> {
  const created = await create(request, admin, `/api/${audience.name}`, audience.name, attributes);
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created);
}

/** A fresh address no other case or run uses. */
export function freshAddress(local = 'reader'): string {
  return `acc-p608-${local}-${randomBytes(4).toString('hex')}@example.com`;
}

/** A segment value no other case uses: records of one case share it, and the campaign filters on it. */
export function segment(): string {
  return `seg-${randomBytes(4).toString('hex')}`;
}

// ---------------------------------------------------------------------------------------------
// Templates (spec C11, C13)
// ---------------------------------------------------------------------------------------------

/**
 * A tenant message template whose variable is the field `firstName`; bulk unless
 * `transactional` is true. Returns its key and row id.
 */
export async function campaignTemplate(
  request: APIRequestContext,
  options: { transactional?: boolean; variables?: Record<string, unknown>; text?: string } = {},
): Promise<{ key: string; id: string }> {
  const key = `acc.p608_${randomBytes(4).toString('hex')}`;
  const text = options.text ?? 'Hello {{ firstName | default("there") }}, news from us.';
  const created = await create(request, admin, TEMPLATES, 'message-templates', {
    key,
    locale: 'en',
    name: `Acceptance ${key}`,
    subject: 'News for {{ firstName | default("you") }}',
    text,
    html: `<p>${text}</p>`,
    variables: { type: 'object', properties: options.variables ?? { firstName: { type: 'string' } } },
    transactional: options.transactional ?? false,
  });
  expect(created.status, show(created)).toBe(201);
  return { key, id: resourceOf(created).id };
}

// ---------------------------------------------------------------------------------------------
// Campaigns, sends and recipients (spec C2–C4)
// ---------------------------------------------------------------------------------------------

/** Creates a campaign of `audience` filtered on `lang` = `lang`; returns it. */
export async function newCampaign(
  request: APIRequestContext,
  audience: Audience,
  templateKey: string,
  extra: Record<string, unknown> = {},
  client: Client = admin,
): Promise<Resource> {
  const created = await create(request, client, `/api/${CAMPAIGNS}`, CAMPAIGNS, {
    name: uniqueName('Acc campaign'),
    collection: audience.name,
    emailField: 'email',
    templateKey,
    filter: [],
    ...extra,
  });
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created);
}

/** A campaign action on `record` of `collection` (campaigns by default), as `client`. */
export function campaignAction(
  request: APIRequestContext,
  client: Client,
  action: string,
  recordId: string,
  parameters: Record<string, unknown> = {},
  options: { idempotencyKey?: string; collection?: string } = {},
): Promise<ActionAnswer> {
  return actionCall(request, client, action, recordId, parameters, { collection: options.collection ?? CAMPAIGNS, idempotencyKey: options.idempotencyKey });
}

/** The send as the admin reads it now. */
export function sendOf(request: APIRequestContext, id: string, client: Client = admin): Promise<Resource> {
  return record(request, SENDS, id, client);
}

/** The sends of a campaign, newest first. */
export function sendsOf(request: APIRequestContext, campaign: string, client: Client = admin): Promise<Resource[]> {
  return listed(request, client, SENDS, `filter[campaign][eq]=${campaign}&sort=-createdAt`);
}

/** The recipients of a send, by address. */
export function recipientsOf(request: APIRequestContext, send: string, client: Client = admin): Promise<Resource[]> {
  return listed(request, client, RECIPIENTS, `filter[send][eq]=${send}&sort=address`);
}

/** Runs `kn-campaigns-run` until the send's status is one of `statuses` (at most `runs` runs); returns the send. */
export async function runUntil(
  request: APIRequestContext,
  send: string,
  statuses: readonly string[],
  runs = 6,
): Promise<Resource> {
  let current = await sendOf(request, send);
  for (let index = 0; index < runs && !statuses.includes(String(current.attributes.status)); index++) {
    await runJob(request, RUN_JOB);
    current = await sendOf(request, send);
  }
  expect(statuses, `send ${send} reached one of ${statuses.join(', ')}: ${JSON.stringify(current.attributes)}`).toContain(
    String(current.attributes.status),
  );
  return current;
}

/** A send's count attribute. */
export function countOf(send: Resource, name: string): number {
  const value = send.attributes[name];
  return typeof value === 'number' ? value : Number.NaN;
}

// ---------------------------------------------------------------------------------------------
// The quota (spec C16), as the platform admin
// ---------------------------------------------------------------------------------------------

/** Sets tenant `tenantId`'s value of the module quota; returns the stored value's id. */
export async function setQuota(request: APIRequestContext, operator: Client, tenantId: string, value: number | null): Promise<string> {
  const base = `/api/admin/tenants/${tenantId}/setting-values`;
  const found = await call(request, operator, 'GET', `${base}?filter[key]=${encodeURIComponent(QUOTA_KEY)}`);
  expect(found.status, show(found)).toBe(200);
  const existing = resourcesOf(found).find((row) => row.attributes.key === QUOTA_KEY);
  const written =
    existing === undefined
      ? await call(request, operator, 'POST', base, { data: { type: 'setting-values', attributes: { key: QUOTA_KEY, scope: 'tenant', value } } })
      : await call(request, operator, 'PATCH', `${base}/${existing.id}`, { data: { type: 'setting-values', id: existing.id, attributes: { value } } });
  expect([200, 201], show(written)).toContain(written.status);
  return resourceOf(written).id;
}

/** Removes tenant `tenantId`'s value of the module quota (cleanup); any status is accepted. */
export async function clearQuota(request: APIRequestContext, operator: Client, tenantId: string, id: string | null): Promise<void> {
  if (id !== null) await call(request, operator, 'DELETE', `/api/admin/tenants/${tenantId}/setting-values/${id}`);
}
