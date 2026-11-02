/**
 * P2.05 — shared helpers for the extended field types and unique constraints specs in ../tests
 * (spec: kn-dev/specs/p2/05-extended-field-types.md). Not a test file.
 *
 * Kelta Next only. No case here is `@contract` (spec §6): the `field-types` and `collections`
 * admin API may change (agent guide rule 2). The contract half, record CRUD with the new types and
 * a composite key, is ../../../api/tests/extended-field-types.spec.ts and runs on both stacks.
 *
 * Status (2026-11-02): none has run. Every case needs slice p2/05: its describe takes
 * `forSlice('p2/05')` (./slices.ts), which tags it `@p2-05` and skips it with "runs when p2/05
 * lands" until the stack has the slice.
 *
 * The HTTP basics are ./tenancy.ts's and the collection helpers ./collections.ts's.
 */
import { expect, type APIRequestContext } from '@playwright/test';
import { show, type UserCollection } from './collections';
import { call, errorsOf, isRecord, resourceOf, resourcesOf, token, type ApiError, type ApiResult, type Client, type Resource } from './tenancy';

// ---------------------------------------------------------------------------------------------
// Field types
// ---------------------------------------------------------------------------------------------

/** The `field-types` row of `key`, or null. */
export async function fieldTypeRow(request: APIRequestContext, client: Client, key: string): Promise<Resource | null> {
  const result = await call(request, client, 'GET', `/api/field-types?filter[key][eq]=${encodeURIComponent(key)}`);
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result)[0] ?? null;
}

/** A fresh tenant field-type key: `CUSTOM_<prefix>_<random>` (spec: Tenant field types contract 2). */
export function customKey(prefix: string): string {
  return `CUSTOM_${prefix}_${token().toUpperCase()}`;
}

/** POST /api/field-types; returns the reply, asserting nothing. */
export function postFieldType(
  request: APIRequestContext,
  client: Client,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/field-types', { data: { type: 'field-types', attributes } });
}

/** PATCH /api/field-types/<id>; returns the reply, asserting nothing. */
export function patchFieldType(
  request: APIRequestContext,
  client: Client,
  id: string,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return call(request, client, 'PATCH', `/api/field-types/${id}`, { data: { type: 'field-types', id, attributes } });
}

/** Deletes a field type; any status is accepted (cleanup). */
export function deleteFieldType(request: APIRequestContext, client: Client, id: string): Promise<ApiResult> {
  return call(request, client, 'DELETE', `/api/field-types/${id}`);
}

// ---------------------------------------------------------------------------------------------
// Records and collections
// ---------------------------------------------------------------------------------------------

/** GET /api/<collection>/<id>'s attributes, asserting 200. */
export async function readAttributes(
  request: APIRequestContext,
  client: Client,
  collection: string,
  id: string,
): Promise<Record<string, unknown>> {
  const result = await call(request, client, 'GET', `/api/${collection}/${id}`);
  expect(result.status, show(result)).toBe(200);
  return resourceOf(result).attributes;
}

/** PATCH /api/collections/<id> with attributes; returns the reply, asserting nothing. */
export function patchCollection(
  request: APIRequestContext,
  client: Client,
  id: string,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return call(request, client, 'PATCH', `/api/collections/${id}`, { data: { type: 'collections', id, attributes } });
}

/** Sets the collection's `uniqueConstraints` to `items` (lists of field names), asserting 200. */
export async function setUniqueConstraints(
  request: APIRequestContext,
  client: Client,
  collection: UserCollection,
  items: readonly (readonly string[])[],
): Promise<void> {
  const result = await patchCollection(request, client, collection.id, {
    uniqueConstraints: items.map((fields) => ({ fields })),
  });
  expect(result.status, `uniqueConstraints of ${collection.name}: ${show(result)}`).toBe(200);
}

/** The errors of a reply whose status is `status`, asserting the status. */
export function errorsWith(result: ApiResult, status: number): ApiError[] {
  expect(result.status, show(result)).toBe(status);
  return errorsOf(result);
}

/** The one `type` error a value of `key` answers at `pointer` (spec: Value contract). */
export function expectTypeError(result: ApiResult, pointer: string, key: string): void {
  const errors = errorsWith(result, 400);
  expect(errors.length, show(result)).toBe(1);
  expect(errors[0].code, show(result)).toBe('type');
  expect(errors[0].title, show(result)).toBe('Validation Error');
  expect(errors[0].detail, show(result)).toBe(`Invalid type, expected ${key}`);
  expect(errors[0].source?.pointer, show(result)).toBe(pointer);
  expect(isRecord(errors[0].meta) ? errors[0].meta.sqlState : undefined, 'no database internals').toBeUndefined();
}
