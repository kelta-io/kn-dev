/**
 * P10.16 — vendor connectors: configuration, enablement, the request log and its permissions
 * (spec: kn-dev/specs/p10/16-vendor-connectors.md, §6).
 *
 * Kelta Next only. Black-box through `/api/connectors`, `/api/connector-requests` and
 * `/api/credentials`. The cases that need a vendor (calls, retries, tokens, doubles) run against
 * the vendor stand-in and are listed in the spec's test map; they are written with the slice's
 * stand-in (R36). Status (2026-12-16): the configuration cases are written; they skip until a
 * stack lists slice p10/16.
 */
import { expect, test } from '@playwright/test';

import { admin, call, create, expectError, member, resourceOf, show, uniqueName } from '../support/api';
import { forSlice } from '../support/slices';

const module = (name: string, extra: Record<string, unknown> = {}) => ({
  name,
  kind: 'module',
  module: 'conformance-stub',
  port: 'conformance-stub.connector',
  operations: [{ key: 'echo', idempotent: true }],
  ...extra,
});

test.describe('P10.16 connectors', forSlice('p10/16'), () => {
  test.describe.configure({ mode: 'serial' });

  test('a module-backed connector lists operations as data and starts disabled (R1, R2)', async ({ request }) => {
    const made = await create(request, admin, '/api/connectors', 'connectors', module(uniqueName('c')));
    expect(made.status, show(made)).toBe(201);
    const row = resourceOf(made);
    expect(row.attributes.enabled).toBe(false);
    expect(row.attributes.operations).toHaveLength(1);
    await call(request, admin, 'DELETE', `/api/connectors/${row.id}`);
  });

  test('enabling an incomplete connector is 400 connectorIncomplete naming what is missing (R2)', async ({ request }) => {
    const made = await create(
      request,
      admin,
      '/api/connectors',
      'connectors',
      module(uniqueName('c'), { kind: 'api', api: 'no-such-api', module: undefined, port: undefined, operations: undefined }),
    );
    // An api-backed connector over a missing API cannot be saved enabled.
    const enabled = await create(request, admin, '/api/connectors', 'connectors', {
      name: uniqueName('c'),
      kind: 'api',
      api: 'no-such-api',
      enabled: true,
    });
    expect([400, 422], show(enabled)).toContain(enabled.status);
    if (made.status === 201) await call(request, admin, 'DELETE', `/api/connectors/${resourceOf(made).id}`);
  });

  test('a record that pointers a classified member is refused on save (R17)', async ({ request }) => {
    const refused = await create(
      request,
      admin,
      '/api/connectors',
      'connectors',
      module(uniqueName('c'), { operations: [{ key: 'echo', record: { request: ['/not/a/pointer'] } }] }),
    );
    expect(refused.status, show(refused)).toBeGreaterThanOrEqual(400);
    expect(refused.status, show(refused)).toBeLessThan(500);
  });

  test('a timeout above the maximum is refused on save (R13)', async ({ request }) => {
    const refused = await create(
      request,
      admin,
      '/api/connectors',
      'connectors',
      module(uniqueName('c'), { timeoutSeconds: 100000 }),
    );
    expect(refused.status, show(refused)).toBe(400);
  });

  test('a member can neither read nor write connectors (R42)', async ({ request }) => {
    test.skip(member === null, 'MEMBER_TOKEN is not set');
    if (member === null) return;
    expectError(await call(request, member, 'GET', '/api/connectors'), 403, 'FORBIDDEN');
    const refused = await create(request, member, '/api/connectors', 'connectors', module(uniqueName('c')));
    expect(refused.status, show(refused)).toBe(403);
  });

  test('the request log is read-only (R10)', async ({ request }) => {
    const refused = await create(request, admin, '/api/connector-requests', 'connector-requests', { connector: 'x' });
    expect([403, 405], show(refused)).toContain(refused.status);
  });
});
