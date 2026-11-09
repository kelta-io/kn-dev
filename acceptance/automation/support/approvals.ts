/**
 * Approval helpers shared by the approvals cases (spec p3/11) and the approvals-in-the-app cases
 * (spec p3/12). Not a test file. Environment: ./api.ts.
 */
import { expect, type APIRequestContext } from '@playwright/test';

import {
  admin,
  call,
  create,
  member,
  need,
  resourceOf,
  resourcesOf,
  show,
  uniqueName,
  update,
  type ApiResult,
  type Client,
  type Resource,
  type Scratch,
  type ScratchField,
} from './api';
import { relatedId } from './flows';

/** The fields most cases use: a title, an amount, a status only approvals write, a manager. */
export const FIELDS: readonly ScratchField[] = [
  { name: 'title', type: 'STRING' },
  { name: 'amount', type: 'INTEGER' },
  { name: 'stage', type: 'STRING', systemMaintained: true },
  { name: 'manager', type: 'LOOKUP', referenceTarget: 'users' },
];

/** The four outcomes' field updates: `stage` names the outcome. */
export const STAGES = {
  submit: [{ field: 'stage', value: 'Submitted' }],
  approve: [{ field: 'stage', value: 'Approved' }],
  reject: [{ field: 'stage', value: 'Rejected' }],
  recall: [{ field: 'stage', value: 'Recalled' }],
};

export interface Crud {
  readonly canCreate?: boolean;
  readonly canRead?: boolean;
  readonly canEdit?: boolean;
  readonly canDelete?: boolean;
}

export async function me(request: APIRequestContext, client: Client): Promise<Resource> {
  const result = await call(request, client, 'GET', '/api/me');
  expect(result.status, show(result)).toBe(200);
  return resourceOf(result);
}

export async function emailOf(request: APIRequestContext, client: Client): Promise<string> {
  return String((await me(request, client)).attributes.email);
}

export async function profileId(request: APIRequestContext, name: string): Promise<string> {
  const result = await call(request, admin, 'GET', `/api/profiles?filter[name][eq]=${encodeURIComponent(name)}`);
  expect(result.status, show(result)).toBe(200);
  const [profile] = resourcesOf(result);
  expect(profile, show(result)).toBeDefined();
  return profile.id;
}

/** Grants the Standard User profile `crud` on `scratch` and waits until the member reads it. */
export async function grantMember(request: APIRequestContext, scratch: Scratch, crud: Crud): Promise<void> {
  const asMember = need(member, 'MEMBER_TOKEN is not set');
  const grant = await call(request, admin, 'POST', '/api/profile-object-permissions', {
    data: {
      type: 'profile-object-permissions',
      attributes: { canCreate: false, canRead: true, canEdit: false, canDelete: false, ...crud },
      relationships: {
        profileId: { data: { type: 'profiles', id: await profileId(request, 'Standard User') } },
        collectionId: { data: { type: 'collections', id: scratch.id } },
      },
    },
  });
  expect(grant.status, show(grant)).toBe(201);
  await expect
    .poll(async () => (await call(request, asMember, 'GET', `/api/${scratch.name}?page[size]=1`)).status, { timeout: 15_000 })
    .toBe(200);
}

export async function postRecord(
  request: APIRequestContext,
  client: Client,
  scratch: Scratch,
  attributes: Record<string, unknown>,
  relationships?: Record<string, unknown>,
): Promise<Resource> {
  const result = await create(request, client, `/api/${scratch.name}`, scratch.name, attributes, relationships);
  expect(result.status, show(result)).toBe(201);
  return resourceOf(result);
}

export function getRecord(request: APIRequestContext, client: Client, scratch: Scratch, id: string): Promise<ApiResult> {
  return call(request, client, 'GET', `/api/${scratch.name}/${id}`);
}

export function patchRecord(
  request: APIRequestContext,
  client: Client,
  scratch: Scratch,
  id: string,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return update(request, client, `/api/${scratch.name}/${id}`, scratch.name, id, attributes);
}

/** POST /api/approval-processes; asserts nothing. */
export function postProcess(
  request: APIRequestContext,
  scratch: Scratch,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return create(request, admin, '/api/approval-processes', 'approval-processes', {
    name: uniqueName('acc-approval').replace(/_/g, '-'),
    displayName: 'Acceptance approval',
    collection: scratch.name,
    fieldUpdates: STAGES,
    ...attributes,
  });
}

/** One step whose approvers are `approvers`. */
export function step(name: string, approvers: readonly Record<string, string>[], extra: Record<string, unknown> = {}) {
  return { name, approvers, ...extra };
}

/** POST /api/approval-requests for `record`; asserts nothing. */
export function submit(
  request: APIRequestContext,
  client: Client,
  scratch: Scratch,
  recordId: string,
  extra: { process?: string; comment?: string } = {},
): Promise<ApiResult> {
  const relationships: Record<string, unknown> = { record: { data: { type: scratch.name, id: recordId } } };
  if (extra.process !== undefined) relationships.process = { data: { type: 'approval-processes', id: extra.process } };
  return create(
    request,
    client,
    '/api/approval-requests',
    'approval-requests',
    extra.comment === undefined ? {} : { comment: extra.comment },
    relationships,
  );
}

export async function submitted(
  request: APIRequestContext,
  client: Client,
  scratch: Scratch,
  recordId: string,
  extra: { process?: string; comment?: string } = {},
): Promise<Resource> {
  const result = await submit(request, client, scratch, recordId, extra);
  expect(result.status, show(result)).toBe(201);
  return resourceOf(result);
}

export async function readRequest(request: APIRequestContext, client: Client, id: string): Promise<Resource> {
  const result = await call(request, client, 'GET', `/api/approval-requests/${id}`);
  expect(result.status, show(result)).toBe(200);
  return resourceOf(result);
}

/** The request's assignments, as `client` reads them. */
export async function assignments(request: APIRequestContext, client: Client, requestId: string): Promise<Resource[]> {
  const result = await call(request, client, 'GET', `/api/approval-assignments?filter[request][eq]=${requestId}`);
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result);
}

/** The one pending assignment of `approverId` on the request. */
export async function pendingFor(request: APIRequestContext, requestId: string, approverId: string): Promise<Resource> {
  const pending = (await assignments(request, admin, requestId)).filter(
    (row) => row.attributes.status === 'PENDING' && relatedId(row, 'approver') === approverId,
  );
  expect(pending, `one pending assignment of ${approverId}`).toHaveLength(1);
  return pending[0];
}

export function decide(
  request: APIRequestContext,
  client: Client,
  assignmentId: string,
  status: 'APPROVED' | 'REJECTED',
  comment?: string,
): Promise<ApiResult> {
  return update(request, client, `/api/approval-assignments/${assignmentId}`, 'approval-assignments', assignmentId, {
    status,
    ...(comment === undefined ? {} : { comment }),
  });
}

export function recall(request: APIRequestContext, client: Client, requestId: string): Promise<ApiResult> {
  return update(request, client, `/api/approval-requests/${requestId}`, 'approval-requests', requestId, { status: 'RECALLED' });
}
