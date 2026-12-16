/**
 * P10.18 helpers: the data-key admin API and the KMS stand-in's control endpoints (spec
 * specs/p10/18-envelope-encryption-kms.md, R27-R32, R44). Not a test file.
 *
 * Environment (the stack is `compose/overlays/kms.yaml`):
 *   PLATFORM_TOKEN      required for every key action: an OIDC session token of a platform admin
 *                       (R31). `API_TOKEN` is tenant A's admin credential, a PAT in these suites:
 *                       the cases that need a refusal use it.
 *   KMS_CONTROL_URL     the stand-in's published address (default http://127.0.0.1:8200).
 *   KMS_TOKEN           the stand-in's bearer token (default `stand-in-token`, the overlay's).
 *
 * Nothing here prints or stores a token.
 */
import { expect, type APIRequestContext } from '@playwright/test';

import { call, type ApiResult, type Resource, resourceOf, resourcesOf } from './events';
import { platform, needPlatform } from './settings';

export const KEYS = '/api/admin/data-keys';
export const ACTIONS = '/api/admin/data-key-actions';

const control = (process.env.KMS_CONTROL_URL ?? 'http://127.0.0.1:8200').replace(/\/+$/, '');
const kmsToken = process.env.KMS_TOKEN ?? 'stand-in-token';

/** The platform admin's session client; a case that needs it skips without PLATFORM_TOKEN. */
export function admin() {
  const client = needPlatform();
  return { label: client.label, base: client.base, token: client.token ?? '' };
}

export const hasPlatformAdmin = platform !== null;

/** A control call on the KMS stand-in (R44): `down`, `up`, `deny/{ref}`, `allow/{ref}`, `rotate/{ref}`. */
export async function kms(request: APIRequestContext, action: string): Promise<void> {
  const reply = await request.post(`${control}/_control/${action}`, {
    headers: { Authorization: `Bearer ${kmsToken}` },
    failOnStatusCode: false,
  });
  expect(reply.status(), `KMS stand-in control ${action}`).toBeLessThan(300);
}

/** The tenant's keys, as the platform admin sees them. */
export async function keysOf(request: APIRequestContext, query = ''): Promise<Resource[]> {
  const listed = await call(request, admin(), 'GET', `${KEYS}${query}`);
  expect(listed.status, JSON.stringify(listed.body)).toBe(200);
  return resourcesOf(listed);
}

/** `POST /api/admin/data-key-actions`; asserts nothing. */
export function act(
  request: APIRequestContext,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return call(request, admin(), 'POST', ACTIONS, { data: { type: 'data-key-actions', attributes } });
}

/** An action that must finish: `201`, status `DONE`; returns the log row. */
export async function done(request: APIRequestContext, attributes: Record<string, unknown>): Promise<Resource> {
  const reply = await act(request, attributes);
  expect(reply.status, JSON.stringify(reply.body)).toBe(201);
  const row = resourceOf(reply);
  expect(row.attributes.status).toBe('DONE');
  return row;
}

/** The ids of the tenant's keys in `state`. */
export async function idsIn(request: APIRequestContext, state: string): Promise<string[]> {
  return (await keysOf(request, `?filter[state]=${state}`)).map((key) => key.id);
}
