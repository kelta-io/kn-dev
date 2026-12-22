/**
 * Helpers for the P6.09 bulk record job cases (spec: kn-dev/specs/p6/09-bulk-jobs.md).
 * Not a test file.
 *
 * A job is created with its file as base64 in the create body (spec C5), runs in the background
 * a batch at a time (C9) and ends COMPLETED, FAILED or CANCELLED. Its results read as JSON:API or,
 * with `Accept: text/csv`, as one CSV file (C12).
 */
import { readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { expect, type APIRequestContext } from '@playwright/test';

import { RUN_WAIT_MS, call, create, resourceOf, resourcesOf, show, uniqueName, until, type ApiResult, type Client, type Resource } from './api';
import { registerSecret } from './run-secrets';

const FIXTURES = resolve(dirname(fileURLToPath(import.meta.url)), '..', 'fixtures');

export const JOBS = '/api/bulk-jobs';
export const RESULTS = '/api/bulk-job-results';
export const PERMISSION = 'BULK_RECORD_JOBS';
export const FINAL_STATUSES = ['COMPLETED', 'FAILED', 'CANCELLED'] as const;

export const CSV = 'text/csv';
export const JSON_FILE = 'application/json';
export const XLSX = 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet';

export type Operation = 'insert' | 'update' | 'upsert' | 'delete';

/** The file member of a create body: `{name, mediaType, content}` with base64 content. */
export interface FileInput {
  readonly name: string;
  readonly mediaType: string;
  readonly content: string;
}

export function csvFile(text: string, name = 'rows.csv'): FileInput {
  return { name, mediaType: CSV, content: Buffer.from(text, 'utf8').toString('base64') };
}

export function jsonFile(rows: unknown, name = 'rows.json'): FileInput {
  return { name, mediaType: JSON_FILE, content: Buffer.from(JSON.stringify(rows), 'utf8').toString('base64') };
}

/** A checked-in workbook under `fixtures/`. */
export function xlsxFixture(name: string): FileInput {
  const bytes = readFileSync(join(FIXTURES, name));
  return { name, mediaType: XLSX, content: bytes.toString('base64') };
}

export interface JobInput {
  readonly operation: Operation;
  readonly collection: string;
  readonly file: FileInput;
  readonly matchField?: string;
  readonly delimiter?: string;
  readonly dryRun?: boolean;
}

/** A selection job (kn-dev spec p8/26 R13): one record action over a list's selection. */
export interface SelectionInput {
  readonly action: string;
  readonly source: { readonly ids: readonly string[] } | { readonly query: string };
  readonly dryRun?: boolean;
}

/** POST a selection job; asserts nothing. */
export function postSelection(request: APIRequestContext, client: Client, input: SelectionInput | Record<string, unknown>): Promise<ApiResult> {
  return create(request, client, JOBS, 'bulk-jobs', { ...input });
}

/** POST a job; asserts nothing. */
export function postJob(request: APIRequestContext, client: Client, input: JobInput): Promise<ApiResult> {
  return create(request, client, JOBS, 'bulk-jobs', { ...input });
}

/** POST a job and expect `201 QUEUED`. */
export async function createJob(request: APIRequestContext, client: Client, input: JobInput): Promise<Resource> {
  const created = await postJob(request, client, input);
  expect(created.status, show(created)).toBe(201);
  const job = resourceOf(created);
  expect(job.attributes.status).toBe('QUEUED');
  return job;
}

export async function readJob(request: APIRequestContext, client: Client, id: string): Promise<Resource> {
  const read = await call(request, client, 'GET', `${JOBS}/${id}`);
  expect(read.status, show(read)).toBe(200);
  return resourceOf(read);
}

export function isFinal(job: Resource): boolean {
  return (FINAL_STATUSES as readonly string[]).includes(String(job.attributes.status));
}

/** Reads the job until it is final; asserts that it got there. */
export async function finished(request: APIRequestContext, client: Client, id: string): Promise<Resource> {
  const job = await until(() => readJob(request, client, id), isFinal, RUN_WAIT_MS);
  expect(isFinal(job), `job ${id} is final: ${JSON.stringify(job.attributes)}`).toBe(true);
  return job;
}

/** Creates a job and waits until it is final. */
export async function runJob(request: APIRequestContext, client: Client, input: JobInput): Promise<Resource> {
  return finished(request, client, (await createJob(request, client, input)).id);
}

/** Every result of a job, by row, through the related link's JSON:API pages. */
export async function resultsOf(request: APIRequestContext, client: Client, id: string, outcome?: string): Promise<Resource[]> {
  const all: Resource[] = [];
  for (let page = 1; ; page += 1) {
    const filter = outcome === undefined ? '' : `&filter[outcome]=${outcome}`;
    const read = await call(request, client, 'GET', `${JOBS}/${id}/results?page[size]=100&page[number]=${page}${filter}`);
    expect(read.status, show(read)).toBe(200);
    const rows = resourcesOf(read);
    all.push(...rows);
    if (rows.length < 100) return all;
  }
}

export interface RawAnswer {
  readonly status: number;
  readonly headers: Record<string, string>;
  readonly text: string;
}

/** A GET with a chosen `Accept`, for the CSV representation (C12). */
export async function getWithAccept(request: APIRequestContext, client: Client, path: string, accept: string): Promise<RawAnswer> {
  if (client.token === null || client.token === '') throw new Error(`${client.label}: a token is required`);
  const response = await request.fetch(`${client.base}${path}`, {
    method: 'GET',
    headers: { Accept: accept, Authorization: `Bearer ${registerSecret(client.token)}` },
    failOnStatusCode: false,
  });
  return { status: response.status(), headers: response.headers(), text: await response.text() };
}

/** Parses an RFC 4180 CSV answer into rows of cells (enough for the results file). */
export function parseCsv(text: string): string[][] {
  const rows: string[][] = [];
  let row: string[] = [];
  let cell = '';
  let quoted = false;
  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i];
    if (quoted) {
      if (ch === '"' && text[i + 1] === '"') {
        cell += '"';
        i += 1;
      } else if (ch === '"') {
        quoted = false;
      } else {
        cell += ch;
      }
    } else if (ch === '"') {
      quoted = true;
    } else if (ch === ',') {
      row.push(cell);
      cell = '';
    } else if (ch === '\n' || ch === '\r') {
      if (ch === '\r' && text[i + 1] === '\n') i += 1;
      row.push(cell);
      rows.push(row);
      row = [];
      cell = '';
    } else {
      cell += ch;
    }
  }
  if (cell !== '' || row.length > 0) {
    row.push(cell);
    rows.push(row);
  }
  return rows;
}

/** The error codes of one result. */
export function codesOf(result: Resource): string[] {
  const errors = result.attributes.errors;
  return Array.isArray(errors) ? errors.map((error) => String((error as Record<string, unknown>).code)) : [];
}

/**
 * A user of a profile of its own holding API_ACCESS and BULK_RECORD_JOBS, called through a PAT the
 * admin mints for it (`/api/admin/users/{id}/tokens`). A built-in profile's system permissions
 * cannot change (spec p2/04), so the member cases need a custom profile: its object and field
 * permissions are the case's to set ({@link grantProfile}), and its BULK_RECORD_JOBS grant (`grant`)
 * the case's to remove ({@link revokeGrant}). Waits until the user may list jobs: a grant reaches
 * authorization through the config broadcast, not on the write (review N2).
 */
export interface BulkMember {
  readonly client: Client;
  readonly profile: string;
  readonly user: string;
  readonly grant: string;
}

export async function bulkMember(request: APIRequestContext, admin: Client, permission: string = PERMISSION): Promise<BulkMember> {
  const created = await create(request, admin, '/api/profiles', 'profiles', {
    name: uniqueName('Acc bulk member'),
    description: 'kn-dev acceptance p6/09',
  });
  expect(created.status, show(created)).toBe(201);
  const profile = resourceOf(created).id;
  const relationships = { profileId: { data: { type: 'profiles', id: profile } } };
  const access = await create(request, admin, '/api/profile-system-permissions', 'profile-system-permissions', { permissionName: 'API_ACCESS' }, relationships);
  expect(access.status, show(access)).toBe(201);
  const grant = await create(request, admin, '/api/profile-system-permissions', 'profile-system-permissions', { permissionName: permission }, relationships);
  expect(grant.status, show(grant)).toBe(201);
  const email = `${uniqueName('acc-bulk-member').replace(/_/g, '-')}@example.test`;
  const user = await create(
    request,
    admin,
    '/api/users',
    'users',
    { email, firstName: 'Bulk', lastName: 'Member', userType: 'INTERNAL', status: 'ACTIVE' },
    relationships,
  );
  expect(user.status, show(user)).toBe(201);
  const userId = resourceOf(user).id;
  const minted = await create(request, admin, `/api/admin/users/${userId}/tokens`, 'personal-access-tokens', {
    name: uniqueName('acc-bulk-member'),
    expiresAt: new Date(Date.now() + 86_400_000).toISOString(),
  });
  expect(minted.status, 'mint the bulk member a PAT').toBe(201);
  const client: Client = { label: 'tenant A bulk member', base: admin.base, token: registerSecret(String(resourceOf(minted).attributes.token)) };
  const listed = await until(() => call(request, client, 'GET', JOBS), (read) => read.status === 200, RUN_WAIT_MS);
  expect(listed.status, `the grant reached ${client.label}: ${show(listed)}`).toBe(200);
  return { client, profile, user: userId, grant: resourceOf(grant).id };
}

/** Deactivates a bulk member's user: its PAT stops working (users are not deleted). */
export async function retireBulkMember(request: APIRequestContext, admin: Client, member: BulkMember): Promise<void> {
  await call(request, admin, 'PATCH', `/api/users/${member.user}`, { data: { type: 'users', id: member.user, attributes: { status: 'INACTIVE' } } });
}

/** Grants `profile` `crud` on `target` and waits until `probe`, a user of it, reads `target`. */
export async function grantProfile(
  request: APIRequestContext,
  admin: Client,
  profile: string,
  target: { readonly id: string; readonly name: string },
  crud: { readonly canCreate?: boolean; readonly canRead?: boolean; readonly canEdit?: boolean; readonly canDelete?: boolean },
  probe: Client,
): Promise<void> {
  const grant = await create(
    request,
    admin,
    '/api/profile-object-permissions',
    'profile-object-permissions',
    { canCreate: false, canRead: true, canEdit: false, canDelete: false, ...crud },
    { profileId: { data: { type: 'profiles', id: profile } }, collectionId: { data: { type: 'collections', id: target.id } } },
  );
  expect(grant.status, show(grant)).toBe(201);
  const read = await until(() => call(request, probe, 'GET', `/api/${target.name}?page[size]=1`), (result) => result.status === 200, RUN_WAIT_MS);
  expect(read.status, `the object grant reached ${probe.label}: ${show(read)}`).toBe(200);
}

/** Removes a grant and waits until `probe` may no longer list jobs. */
export async function revokeGrant(request: APIRequestContext, admin: Client, grantId: string, probe: Client): Promise<void> {
  const removed = await call(request, admin, 'DELETE', `/api/profile-system-permissions/${grantId}`);
  expect(removed.status, show(removed)).toBe(204);
  await until(() => call(request, probe, 'GET', JOBS), (read) => read.status === 403, RUN_WAIT_MS);
}
