/**
 * Helpers for the API-call cases (spec p6/10): approved hosts, APIs, their derived tools, and the
 * echo API of the test stacks' GitHub stand-in (spec p6/10 C20). Not a test file.
 *
 * Environment (besides support/api.ts):
 *   API_STAND_IN_URL   the stand-in's admin API (plain HTTP), e.g. http://127.0.0.1:8027. The
 *                      cases that read what was sent skip without it.
 *   API_STAND_IN_HOST  the echo API's host as the stack reaches it (default `api.stand-in.test`). The
 *                      platform's `apis.call.private-hosts` lists `<host>:443` in the test overlays.
 *   API_STAND_IN_PRIVATE_HOST  the same stand-in under a name that resolves to a private address and
 *                      is in no allowed-host list (default `api-private.stand-in.test`).
 *   ADMIN_PAT          optional. A PAT of tenant A's admin, for the PAT-consent case (C15).
 */
import { expect, type APIRequestContext } from '@playwright/test';

import {
  call,
  create,
  isRecord,
  resourceOf,
  resourcesOf,
  show,
  uniqueName,
  type ApiResult,
  type Client,
  type Resource,
} from './api';

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

const standInAdmin = (optional('API_STAND_IN_URL') ?? '').replace(/\/+$/, '');

/** The echo API's host, and its base URL as an API names it. */
export const ECHO_HOST = optional('API_STAND_IN_HOST') ?? 'api.stand-in.test';
export const ECHO_BASE = `https://${ECHO_HOST}/echo`;

/** A second name of the stand-in that the stack resolves to a private address, not platform-allowed. */
export const PRIVATE_HOST = optional('API_STAND_IN_PRIVATE_HOST') ?? 'api-private.stand-in.test';

/** Whether the stand-in's admin API is configured. */
export const hasStandIn = standInAdmin !== '';

export const adminPat: Client | null =
  optional('ADMIN_PAT') === null
    ? null
    : { label: 'tenant A admin PAT', base: (optional('API_BASE_URL') ?? '').replace(/\/+$/, ''), token: optional('ADMIN_PAT') };

/** The credential types of spec p6/10 C6. */
export const API_KEY = 'api-key';
export const BEARER_TOKEN = 'bearer-token';
export const BASIC_AUTH = 'basic-auth';

/** The api tool's error names (spec p6/10 C11). */
export const API_ERRORS = [
  'Api.ClientError',
  'Api.RateLimited',
  'Api.ServerError',
  'Api.UnexpectedStatus',
  'Api.Unreachable',
  'Api.DestinationBlocked',
  'Api.CredentialUnavailable',
  'Api.ResponseTooLarge',
  'Api.InvalidResponse',
  'Api.BudgetExceeded',
] as const;

/** A name for an `apis` item or an operation key: lower case, dashes. */
export function apiName(prefix = 'acc-api'): string {
  return uniqueName(prefix).replace(/_/g, '-');
}

/** The derived tool key of an operation (C3). */
export function toolKey(api: string, operation: string): string {
  return `api.${api}.${operation}`;
}

// ---------------------------------------------------------------------------------------------
// Approved hosts (C2).
// ---------------------------------------------------------------------------------------------

export function postEgressHost(
  request: APIRequestContext,
  client: Client,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return create(request, client, '/api/egress-hosts', 'egress-hosts', {
    description: 'Acceptance host',
    ...attributes,
  });
}

/** Ensures the echo host is approved in the client's tenant; returns the item (existing or new). */
export async function approveEchoHost(request: APIRequestContext, client: Client): Promise<Resource> {
  const existing = await call(request, client, 'GET', `/api/egress-hosts?filter[host][eq]=${ECHO_HOST}`);
  expect(existing.status, show(existing)).toBe(200);
  const rows = resourcesOf(existing);
  if (rows.length > 0) return rows[0];
  const created = await postEgressHost(request, client, { host: ECHO_HOST });
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created);
}

export async function deleteEgressHost(request: APIRequestContext, client: Client, id: string): Promise<ApiResult> {
  return call(request, client, 'DELETE', `/api/egress-hosts/${id}`);
}

// ---------------------------------------------------------------------------------------------
// APIs (C1) and their operations (Annex A).
// ---------------------------------------------------------------------------------------------

export interface Operation {
  readonly key: string;
  readonly method: 'GET' | 'HEAD' | 'POST' | 'PUT' | 'PATCH' | 'DELETE' | string;
  readonly path: string;
  readonly [member: string]: unknown;
}

/** An echo operation: `GET /echo/items/{id}` with an optional query `status` and a tag header. */
export function echoGet(key = 'get-item', extra: Record<string, unknown> = {}): Operation {
  return {
    key,
    displayName: 'Get item',
    method: 'GET',
    path: '/items/{id}',
    parameters: {
      path: { type: 'object', required: ['id'], properties: { id: { type: 'string' } } },
      query: {
        type: 'object',
        properties: {
          status: { type: 'integer' },
          failTimes: { type: 'integer' },
          delayMs: { type: 'integer' },
          type: { type: 'string' },
          size: { type: 'integer' },
          redirect: { type: 'string' },
          echoQuery: { type: 'boolean' },
          tags: { type: 'array', items: { type: 'string' } },
        },
      },
      headers: { type: 'object', properties: { 'X-Acc-Tag': { type: 'string' } } },
    },
    response: { schema: { type: 'object' } },
    ...extra,
  };
}

/** An echo operation: `POST /echo/items` with a JSON body. */
export function echoPost(key = 'create-item', extra: Record<string, unknown> = {}): Operation {
  return {
    key,
    displayName: 'Create item',
    method: 'POST',
    path: '/items',
    parameters: {
      query: { type: 'object', properties: { status: { type: 'integer' } } },
      headers: { type: 'object', properties: { 'X-Acc-Tag': { type: 'string' } } },
    },
    body: { type: 'object' },
    response: { schema: { type: 'object' } },
    ...extra,
  };
}

export function postApi(
  request: APIRequestContext,
  client: Client,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return create(request, client, '/api/apis', 'apis', {
    name: apiName(),
    displayName: 'Acceptance API',
    baseUrl: ECHO_BASE,
    operations: [echoGet()],
    ...attributes,
  });
}

/** Creates an API and returns it; asserts 201. */
export async function createApi(
  request: APIRequestContext,
  client: Client,
  attributes: Record<string, unknown> = {},
): Promise<Resource> {
  const created = await postApi(request, client, attributes);
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created);
}

export async function deleteApi(request: APIRequestContext, client: Client, id: string): Promise<void> {
  await call(request, client, 'DELETE', `/api/apis/${id}`);
}

/** The `flow-tools` row of `key`, or null. */
export async function toolRow(request: APIRequestContext, client: Client, key: string): Promise<Resource | null> {
  const result = await call(request, client, 'GET', `/api/flow-tools?filter[key][eq]=${encodeURIComponent(key)}`);
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result)[0] ?? null;
}

// ---------------------------------------------------------------------------------------------
// Flows that call an api tool.
// ---------------------------------------------------------------------------------------------

/**
 * A one-task definition: the tool's result at `$.result`. A `Caught` pass state is added only when
 * `task` has a `catch`, since an unreachable state fails the flow's validation (spec p3/02).
 */
export function callDefinition(
  tool: string,
  parameters: Record<string, unknown>,
  task: Record<string, unknown> = {},
): Record<string, unknown> {
  const states: Record<string, unknown> = {
    Call: { type: 'task', tool, parameters, resultPath: '$.result', end: true, ...task },
  };
  if (task.catch !== undefined) states.Caught = { type: 'pass', end: true };
  return { startAt: 'Call', states };
}

/** A map over `$.input.items`, calling `tool` once per item with `path.id` from `$.item.id`. */
export function mapDefinition(tool: string, tag: string): Record<string, unknown> {
  return {
    startAt: 'Each',
    states: {
      Each: {
        type: 'map',
        itemsPath: '$.input.items',
        maxConcurrency: 4,
        iterator: {
          startAt: 'Call',
          states: {
            Call: {
              type: 'task',
              tool,
              parameters: { path: { 'id.$': '$.item.id' }, headers: { 'X-Acc-Tag': tag } },
              resultSelector: { 'echoed.$': '$.body.path' },
              end: true,
            },
          },
        },
        resultPath: '$.result',
        end: true,
      },
    },
  };
}

// ---------------------------------------------------------------------------------------------
// The stand-in's record of what was sent (C20).
// ---------------------------------------------------------------------------------------------

export interface Sent {
  readonly method: string;
  readonly path: string;
  readonly query: Record<string, string | string[]>;
  readonly headers: Record<string, string>;
  readonly body: unknown;
}

/** The requests the echo API recorded with `X-Acc-Tag: tag`, oldest first. */
export async function sentWith(request: APIRequestContext, tag: string): Promise<Sent[]> {
  if (!hasStandIn) throw new Error('API_STAND_IN_URL is required (see support/apis.ts)');
  const response = await request.get(`${standInAdmin}/_admin/echo/requests?tag=${encodeURIComponent(tag)}`, {
    failOnStatusCode: false,
  });
  expect(response.status(), await response.text()).toBe(200);
  const parsed: unknown = await response.json();
  const rows = isRecord(parsed) && Array.isArray(parsed.requests) ? parsed.requests : [];
  return rows.filter(isRecord) as unknown as Sent[];
}

/** A tag no other case uses, for `X-Acc-Tag`. */
export function tag(): string {
  return uniqueName('acc-tag').replace(/_/g, '-');
}

/** The task step of a run (the first step whose `state` is `name`). */
export function stepNamed(steps: Resource[], name: string): Resource | undefined {
  return steps.find((step) => step.attributes.stateName === name);
}
