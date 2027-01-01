/**
 * Helpers for kn-observability's metrics cases (spec p5/18). Not a test file.
 *
 * The routes are module routes of the distribution platform module kn-observability (spec p5/18
 * C8): `<API_BASE_URL>/modules/kn-observability/metrics/{summary,series,endpoints}`, JSON:API. Their
 * numbers are span metrics over the edge's entry spans (C2): a request is counted after the trace
 * export, the generator's collection and its remote write to the metrics store, so a case that
 * looks for its own requests polls (METRICS_WAIT_MS).
 *
 * Counts come from PromQL `increase`, which can miss the first increments of a series the
 * generator has just created; a case asserts "at least one" or compares tenants, never an exact
 * count.
 *
 * Environment: support/api.ts's and support/observability.ts's (PLATFORM_*), nothing else.
 */
import { randomBytes } from 'node:crypto';
import { request as httpRequest } from 'node:http';
import { request as httpsRequest } from 'node:https';

import { expect, type APIRequestContext } from '@playwright/test';

import { call, resourceOf, resourcesOf, show, until, type ApiResult, type Client, type Resource } from './api';
import { MODULE, query } from './observability';

/** How long a case waits for its own requests to be counted. */
export const METRICS_WAIT_MS = 150_000;

/** The metric names `filter[metric]` takes (C8). */
export const METRICS = ['requests', 'client-errors', 'server-errors', 'auth-failures', 'rate-limited', 'latency'] as const;

type Params = Record<string, string | number>;

/** The range from `from` (a time in ms) to now, as `filter[from]` and `filter[to]`. */
export function since(from: number): Params {
  return { 'filter[from]': new Date(from).toISOString(), 'filter[to]': new Date().toISOString() };
}

/** `GET …/metrics/summary` with `params`. */
export function summary(request: APIRequestContext, client: Client, params: Params = {}): Promise<ApiResult> {
  return call(request, client, 'GET', `${MODULE}/metrics/summary${query(params)}`);
}

/** `GET …/metrics/series` with `params`. */
export function series(request: APIRequestContext, client: Client, params: Params = {}): Promise<ApiResult> {
  return call(request, client, 'GET', `${MODULE}/metrics/series${query(params)}`);
}

/** `GET …/metrics/endpoints` with `params`. */
export function endpoints(request: APIRequestContext, client: Client, params: Params = {}): Promise<ApiResult> {
  return call(request, client, 'GET', `${MODULE}/metrics/endpoints${query(params)}`);
}

/** A number attribute of `resource`, asserted to be one. */
export function num(resource: Resource, name: string): number {
  const value = resource.attributes[name];
  expect(typeof value, `${name} in ${JSON.stringify(resource)}`).toBe('number');
  return value as number;
}

/** The summary resource of `result`, asserted to be a `200` `metric-summaries`. */
export function summaryOf(result: ApiResult): Resource {
  expect(result.status, show(result)).toBe(200);
  const resource = resourceOf(result);
  expect(resource.type).toBe('metric-summaries');
  return resource;
}

/** Polls `client`'s summary over `params` until `attribute` is at least `min`; returns that summary. */
export async function waitForSummary(
  request: APIRequestContext,
  client: Client,
  params: () => Params,
  attribute: string,
  min: number,
): Promise<Resource> {
  const last = await until(
    () => summary(request, client, params()),
    (result) => result.status === 200 && Number(resourceOf(result).attributes[attribute] ?? 0) >= min,
    METRICS_WAIT_MS,
  );
  const resource = summaryOf(last);
  expect(num(resource, attribute), `${attribute} in ${client.label}'s summary: ${show(last)}`).toBeGreaterThanOrEqual(min);
  return resource;
}

/** Polls `client`'s endpoints over `params` until a row matches `accept`; returns that row. */
export async function waitForEndpoint(
  request: APIRequestContext,
  client: Client,
  params: () => Params,
  accept: (row: Resource) => boolean,
): Promise<Resource> {
  const last = await until(
    () => endpoints(request, client, params()),
    (result) => result.status === 200 && resourcesOf(result).some(accept),
    METRICS_WAIT_MS,
  );
  expect(last.status, show(last)).toBe(200);
  const row = resourcesOf(last).find(accept);
  expect(row, `an endpoint row in ${client.label}'s endpoints: ${show(last)}`).toBeDefined();
  return row as Resource;
}

/** The total `requests` of every row of a `200` endpoints answer. */
export function totalRequests(result: ApiResult): number {
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result).reduce((sum, row) => sum + Number(row.attributes.requests ?? 0), 0);
}

/**
 * Opens `client`'s realtime socket (`<base>/ws/realtime`, spec p2/02: the token is a subprotocol
 * entry), holds it `holdMs` and drops it. Resolves with the handshake's status: `101`, or the refusal's.
 */
export function openSocket(client: Client, holdMs: number): Promise<number> {
  const url = new URL(`${client.base}/ws/realtime`);
  const open = url.protocol === 'https:' ? httpsRequest : httpRequest;
  return new Promise((resolve, reject) => {
    const outgoing = open(url, {
      headers: {
        Connection: 'Upgrade',
        Upgrade: 'websocket',
        'Sec-WebSocket-Version': '13',
        'Sec-WebSocket-Key': randomBytes(16).toString('base64'),
        'Sec-WebSocket-Protocol': `kn.realtime.v1, kn.bearer.${client.token ?? ''}`,
      },
      timeout: 30_000,
    });
    outgoing.on('upgrade', (incoming, socket) => {
      socket.on('error', () => undefined);
      setTimeout(() => {
        socket.destroy();
        resolve(incoming.statusCode ?? 0);
      }, holdMs);
    });
    outgoing.on('response', (incoming) => {
      incoming.resume();
      resolve(incoming.statusCode ?? 0);
    });
    outgoing.on('timeout', () => outgoing.destroy(new Error('openSocket: no answer in 30 s')));
    outgoing.on('error', reject);
    outgoing.end();
  });
}
