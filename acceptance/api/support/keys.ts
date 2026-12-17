/**
 * P10.18 helpers for the field-protection suite: the data-key actions and the KMS stand-in's
 * control endpoints (spec specs/p10/18-envelope-encryption-kms.md, R27-R31, R44). Not a test file.
 *
 * Environment (the stack is `compose/overlays/kms.yaml`):
 *   PLATFORM_TOKEN   an OIDC session token of a platform admin (R31). Cases that need it skip without it.
 *   PLATFORM_BASE_URL optional, default API_BASE_URL.
 *   KMS_CONTROL_URL  the stand-in's published address (default http://127.0.0.1:8200).
 *   KMS_TOKEN        the stand-in's bearer token (default `stand-in-token`, the overlay's).
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { call, type ApiResult, type Client } from './collections';

const trim = (value: string): string => value.trim().replace(/\/+$/, '');
const platformToken = process.env.PLATFORM_TOKEN?.trim() || null;
const platformBase = trim(process.env.PLATFORM_BASE_URL ?? process.env.API_BASE_URL ?? '');
const control = trim(process.env.KMS_CONTROL_URL ?? 'http://127.0.0.1:8200');
const kmsToken = process.env.KMS_TOKEN ?? 'stand-in-token';

export const KEYS = '/api/admin/data-keys';
export const ACTIONS = '/api/admin/data-key-actions';
export const hasPlatformAdmin = platformToken !== null;

/** The platform admin's session client; skips the calling case without PLATFORM_TOKEN. */
export function platformAdmin(): Client {
  if (platformToken === null) {
    test.skip(true, 'needs PLATFORM_TOKEN (a platform admin session)');
  }
  return { label: 'platform admin', base: platformBase, token: platformToken ?? '' } as Client;
}

/** A control call on the KMS stand-in: `down`, `up`, `deny/{ref}`, `allow/{ref}`, `rotate/{ref}`. */
export async function kms(request: APIRequestContext, action: string): Promise<void> {
  const reply = await request.post(`${control}/_control/${action}`, {
    headers: { Authorization: `Bearer ${kmsToken}` },
    failOnStatusCode: false,
  });
  expect(reply.status(), `KMS stand-in control ${action}`).toBeLessThan(300);
}

/** `POST /api/admin/data-key-actions`; asserts nothing. */
export function act(request: APIRequestContext, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, platformAdmin(), 'POST', ACTIONS, {
    data: { type: 'data-key-actions', attributes },
  });
}

/** An action that must finish: `201` and status `DONE`. */
export async function done(request: APIRequestContext, attributes: Record<string, unknown>): Promise<void> {
  const reply = await act(request, attributes);
  expect(reply.status, JSON.stringify(reply.body)).toBe(201);
}
