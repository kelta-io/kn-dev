/**
 * Helpers for the credentials vault spec (spec p3/05). Not a test file.
 *
 * Tenant credentials are the config type `credentials` on its generic routes; tests are
 * `/api/credential-tests`. Platform credentials are `/api/admin/platform-credentials` and
 * `/api/admin/platform-credential-tests`. The secret is `secret`, an input-only member of those
 * routes: no answer ever carries it, so every helper here that writes one also checks the raw body.
 */
import { expect, type APIRequestContext } from '@playwright/test';

import { call, create, resourceOf, show, uniqueName, type ApiResult, type Client, type Resource } from './api';
import { registerSecret } from './run-secrets';

/** The tenant credential type slice p3/05 ships (spec p3 → Decisions, Q5). */
export const GITHUB_TOKEN = 'github-token';
/** The platform credential type slice p3/05 ships: kn-notify's SMTP authentication. */
export const SMTP_LOGIN = 'smtp-login';

/**
 * A recognisable secret value. Every case greps whole answers for it, so a leak anywhere in a
 * document (an attribute, `meta`, an error's detail) fails the case. It is registered with the
 * run's secret inventory (./run-secrets.ts), so a leak into the retained output fails the scan.
 */
export function canary(): string {
  return registerSecret(`kn-canary-${uniqueName('secret').replace(/_/g, '-')}`);
}

/** The raw text of an answer, for leak checks. */
export function rawOf(result: ApiResult): string {
  return JSON.stringify(result.body);
}

/** Asserts that `value` appears nowhere in `result`. */
export function expectNoLeak(result: ApiResult, value: string): void {
  expect(rawOf(result).includes(value), `the secret leaked: ${show(result)}`).toBe(false);
}

/** The `source.pointer` of every error in `result`. */
export function pointersOf(result: ApiResult): (string | undefined)[] {
  return ((result.body.errors as { source?: { pointer?: string } }[] | undefined) ?? []).map((e) => e.source?.pointer);
}

export function postCredential(
  request: APIRequestContext,
  client: Client,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return create(request, client, '/api/credentials', 'credentials', {
    name: uniqueName('acc-cred').replace(/_/g, '-'),
    credentialType: GITHUB_TOKEN,
    description: 'Acceptance credential',
    properties: { apiBaseUrl: 'https://api.github.com', repository: 'example/config' },
    ...attributes,
  });
}

/** Creates a tenant credential and returns its resource; asserts 201 and no leak of `secret`. */
export async function createCredential(
  request: APIRequestContext,
  client: Client,
  attributes: Record<string, unknown> = {},
): Promise<Resource> {
  const created = await postCredential(request, client, attributes);
  expect(created.status, show(created)).toBe(201);
  const secret = attributes.secret;
  if (secret !== undefined && secret !== null) {
    for (const value of Object.values(secret as Record<string, unknown>)) expectNoLeak(created, String(value));
  }
  return resourceOf(created);
}

export async function deleteCredential(request: APIRequestContext, client: Client, id: string): Promise<void> {
  const removed = await call(request, client, 'DELETE', `/api/credentials/${id}`);
  expect(removed.status, show(removed)).toBe(204);
}

/** POST /api/credential-tests for `credentialId`; asserts nothing. */
export function testCredential(request: APIRequestContext, client: Client, credentialId: string): Promise<ApiResult> {
  return create(request, client, '/api/credential-tests', 'credential-tests', {}, {
    credential: { data: { type: 'credentials', id: credentialId } },
  });
}

export function postPlatformCredential(
  request: APIRequestContext,
  client: Client,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return create(request, client, '/api/admin/platform-credentials', 'platform-credentials', {
    name: uniqueName('acc-smtp').replace(/_/g, '-'),
    credentialType: SMTP_LOGIN,
    description: 'Acceptance SMTP login',
    properties: { host: 'smtp.example.com', username: 'acceptance' },
    ...attributes,
  });
}

export async function deletePlatformCredential(request: APIRequestContext, client: Client, id: string): Promise<void> {
  const removed = await call(request, client, 'DELETE', `/api/admin/platform-credentials/${id}`);
  expect(removed.status, show(removed)).toBe(204);
}

/** POST /api/admin/platform-credential-tests for `credentialId`; asserts nothing. */
export function testPlatformCredential(
  request: APIRequestContext,
  client: Client,
  credentialId: string,
): Promise<ApiResult> {
  return create(request, client, '/api/admin/platform-credential-tests', 'platform-credential-tests', {}, {
    credential: { data: { type: 'platform-credentials', id: credentialId } },
  });
}
