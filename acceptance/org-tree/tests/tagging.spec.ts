/**
 * P9.04 — fail-closed surface tagging: every operation's `x-kn-tree` decides what a non-root
 * binding reaches, at the edge and in core (spec: kn-dev/specs/p9/04-surface-tagging.md → R4,
 * R11, R13, R14, R17–R19, C8). Kelta Next suite, black-box.
 *
 * The sweep reads kn-protocol's generated table in place (`kn-protocol/generated/tree-operations.json`,
 * spec R6): the contract is the expectation, so a tag change moves the case with it.
 *
 * Environment: support/org-tree.ts and support/sign-in.ts (OIDC_ISSUER, OIDC_CLIENT_ID and
 * OIDC_REDIRECT_URI required). The fixture is slice p9/03's (support/reach.ts): one person holding
 * System Administrator at A, so a refusal at A is the tree's, never the profile's.
 */
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { test, expect } from '@playwright/test';

import {
  admin,
  call,
  checkHeadroom,
  errorsOf,
  expectError,
  expectStatus,
  isRecord,
  resourceOf,
  resourcesOf,
  RUN,
  type Method,
} from '../support/org-tree';
import { buildWorld, tearDown, type World } from '../support/reach';
import { asBearer, claimId, issuer, issuerCall, oidcClient, SIGN_IN_WAIT } from '../support/sign-in';
import { forSlice } from '../support/slices';
import { wire } from '../../support/wire';

/** One entry of `tree-operations.json` (spec R6). */
interface TreeOperation {
  owner: string;
  base: 'root' | 'issuer';
  tenant: boolean;
  pattern: string;
  method: string;
  operationId: string;
  file: string;
  tree: { scope: 'reach' | 'self' | 'subtree-admin' | 'root-only' | 'public'; until?: string; detail?: string };
}

const TABLE = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', 'kn-protocol', 'generated', 'tree-operations.json');

function treeOperations(): TreeOperation[] {
  const parsed: unknown = JSON.parse(readFileSync(TABLE, 'utf8'));
  if (!isRecord(parsed) || !Array.isArray(parsed.operations)) {
    throw new Error(`${TABLE}: no operations list (spec R6)`);
  }
  return parsed.operations as TreeOperation[];
}

/** A well-formed id that names nothing: the refusal comes before any lookup (spec R11, R14). */
const NOBODY = wire('org', '00000000-0000-7000-8000-000000000000');

/** The owners the sweep calls directly, as the registry names them (spec Terms, R6). */
const CORE = 'core';
const IDENTITY = 'kn-identity';
const NOTIFY = 'kn-notify';

/**
 * Every operation a non-root binding may call (spec R4, §5 Q1–Q2, decided), as
 * `<owner> <method> <pattern>`: 02 R28's, 03 R34's and 08 R10's lists, Q1's and Q2's caller routes,
 * and kn-identity's self-verifying bearer routes (R3a).
 */
const OPEN = [
  ...['GET /api/{collection}', 'POST /api/{collection}', 'GET /api/{collection}/{id}', 'PATCH /api/{collection}/{id}', 'DELETE /api/{collection}/{id}'],
  ...['GET /api/me', 'GET /api/me/org-assignments', 'GET /api/me/permissions', 'GET /api/me/settings', 'GET /api/me/settings/{key}'],
  ...['GET /api/ui/manifest', 'GET /api/ui/messages', 'GET /api/ui/safe/manifest', 'GET /api/ui/safe/messages'],
  ...['setting-values', 'list-views', 'ui-menus'].flatMap((r) => [
    `GET /api/me/${r}`, `POST /api/me/${r}`, `GET /api/me/${r}/{id}`, `PATCH /api/me/${r}/{id}`, `DELETE /api/me/${r}/{id}`,
  ]),
  ...['GET /api/me/tokens', 'POST /api/me/tokens', 'GET /api/me/tokens/{id}', 'DELETE /api/me/tokens/{id}'],
  // spec p9/07 R31, R32, R8, R20: the node admin's literal operations
  ...['org-nodes', 'org-assignments'].flatMap((r) => [
    `GET /api/${r}`, `POST /api/${r}`, `GET /api/${r}/{id}`, `PATCH /api/${r}/{id}`, `DELETE /api/${r}/{id}`,
  ]),
  ...['GET /api/org-node-types', 'GET /api/org-node-types/{id}', 'GET /api/users', 'GET /api/users/{id}', 'PATCH /api/users/{id}'],
  ...['GET /api/admin/users/{userId}/tokens', 'GET /api/admin/users/{userId}/tokens/{id}', 'DELETE /api/admin/users/{userId}/tokens/{id}'],
  ...['GET /api/assignable-profiles', 'POST /api/org-node-invitations'],
  // spec p9/11 R24: a node's usage, in reach
  'GET /api/org-node-usage',
  // spec p9/13 R7: a node admin's count of the nodes in reach
  'GET /api/org-nodes/_aggregate',
  // spec p9/12 R2, R7: a node admin reads templates and provisions below its node
  ...['GET /api/org-node-templates', 'GET /api/org-node-templates/{id}', 'POST /api/org-node-provisions'],
  // spec p9/07 R29, R30, R32: a node admin's branding values and their choices
  ...['GET /api/admin/setting-values', 'POST /api/admin/setting-values', 'GET /api/admin/setting-values/{id}'],
  ...['PATCH /api/admin/setting-values/{id}', 'DELETE /api/admin/setting-values/{id}', 'GET /api/setting-choices'],
].map((op) => `${CORE} ${op}`)
  .concat(['GET /api/notify/push-devices', 'POST /api/notify/push-devices', 'DELETE /api/notify/push-devices/{id}'].map((op) => `${NOTIFY} ${op}`))
  .concat(
    [
      'POST /device-approvals', 'GET /device-sessions', 'GET /device-sessions/{id}', 'DELETE /device-sessions/{id}', 'POST /user-sign-outs',
      'GET /mfa-factors', 'DELETE /mfa-factors/{id}', 'GET /federated-identities', 'DELETE /federated-identities/{id}',
      'GET /app-consents', 'GET /app-consents/{id}', 'DELETE /app-consents/{id}', 'POST /auth/password/change', 'GET /userinfo', 'POST /userinfo',
      // spec p9/07 R32: kn-identity's admin operations ask core's admission (R24, R25)
      'POST /user-invitations', 'POST /admin-password-resets', 'POST /account-unlocks', 'POST /email-verifications',
      'GET /user-delivery-work/{operationId}',
    ].map((op) => `${IDENTITY} ${op}`),
  )
  .sort();

/**
 * The operations slice p9/05 opens (spec p9/05 → The tags, C7), open once its implementation PR
 * removes `p9/05` from `tree-state.json`'s `pendingSlices` (spec R5).
 */
const OPEN_P905 = [
  'GET /api/_search', 'GET /api/{collection}/_aggregate',
  'GET /api/{collection}/{id}/_history', 'GET /api/{collection}/{id}/_history/{version}', 'GET /api/{collection}/{id}/_diff',
  'GET /api/metric-definitions', 'GET /api/metric-definitions/{name}', 'GET /api/metric-definitions/{name}/results', 'GET /api/metric-definitions/{name}/drivers',
  'GET /api/collection-definitions', 'GET /api/collection-definitions/{name}', 'GET /api/ui-views/{name}/render', 'GET /ws/realtime',
].map((op) => `${CORE} ${op}`);

/**
 * The operations slice p9/06 opens (spec p9/06 R53, R55, R66): its `reach` and `self` retags,
 * kn-files' and kn-mcp's operations, and no config write (R35).
 */
const OPEN_P906 = [
  ...[
    'GET /api/agent-record-pages/{collection}', 'GET /api/agent-views', 'GET /api/agent-views/{name}',
    'GET /api/approval-assignments', 'GET /api/approval-assignments/{id}', 'PATCH /api/approval-assignments/{id}',
    'GET /api/approval-requests', 'POST /api/approval-requests', 'GET /api/approval-requests/{id}', 'PATCH /api/approval-requests/{id}',
    'GET /api/bulk-jobs', 'POST /api/bulk-jobs', 'GET /api/bulk-jobs/{id}/results',
    'GET /api/document-template-options', 'GET /api/documents', 'POST /api/documents', 'GET /api/documents/{id}',
    'PATCH /api/documents/{id}', 'DELETE /api/documents/{id}', 'GET /api/documents/{id}/file', 'GET /api/documents/{id}/pages/{n}',
    'GET /api/flow-run-steps/{id}', 'GET /api/flow-runs', 'POST /api/flow-runs', 'GET /api/flow-runs/_aggregate',
    'GET /api/flow-runs/{id}', 'PATCH /api/flow-runs/{id}', 'GET /api/flow-runs/{id}/signals', 'GET /api/flow-runs/{id}/steps',
    'GET /api/flow-signals', 'POST /api/flow-signals', 'GET /api/flow-signals/{id}',
    'GET /api/launchable-flows', 'GET /api/launchable-flows/{id}',
    'GET /api/operation-plans', 'POST /api/operation-plans', 'GET /api/operation-plans/{id}', 'PATCH /api/operation-plans/{id}',
  ].map((op) => `${CORE} ${op}`),
  ...[
    'GET /modules/kn-files/attachments', 'POST /modules/kn-files/attachments', 'GET /modules/kn-files/attachments/{id}',
    'DELETE /modules/kn-files/attachments/{id}', 'POST /modules/kn-files/attachments/{id}/completions',
    'GET /modules/kn-files/attachments/{id}/content', 'POST /modules/kn-files/attachments/{id}/download-links',
  ].map((op) => `module:kn-files ${op}`),
  ...['GET /modules/kn-mcp', 'POST /modules/kn-mcp', 'GET /modules/kn-mcp/admin', 'POST /modules/kn-mcp/admin'].map((op) => `module:kn-mcp ${op}`),
];

const STATE = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', 'kn-protocol', 'schemas', 'tree', 'tree-state.json');

/** `tree-state.json`'s `pendingSlices` (spec R5). */
function pendingSlices(): string[] {
  const parsed: unknown = JSON.parse(readFileSync(STATE, 'utf8'));
  if (!isRecord(parsed) || !Array.isArray(parsed.pendingSlices)) {
    throw new Error(`${STATE}: no pendingSlices list (spec R5)`);
  }
  return parsed.pendingSlices.map(String);
}

const ORG_NODE_NOT_ENFORCED = 'ORG_NODE_NOT_ENFORCED';

test.describe('P9.04 surface tagging', forSlice('p9/04'), () => {
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let world: World | undefined;

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(240_000);
    await checkHeadroom(request);
    world = await buildWorld(playwright, request, 'tg');
  });

  test.afterAll(async ({ request }) => {
    await tearDown(request, world);
  });

  function w(): World {
    return world as World;
  }

  /**
   * Whether kn-notify serves this stack: without it `/api/notify/**` falls to core's `/api/**`,
   * which answers a record route's 404 (reviewer bot S6).
   */
  async function notifyServes(request: Parameters<typeof call>[0]): Promise<boolean> {
    return (await call(request, admin, 'GET', '/api/notify/email-messages?page[size]=1')).status !== 404;
  }

  /** The pattern with every `{name}` filled: the fixture's collection, else an id that names nothing. */
  function concrete(pattern: string): string {
    return pattern.replace(/\{([^}]+)\}/g, (_, name: string) => (name === 'collection' ? w().nodeCol.name : NOBODY));
  }

  test('every root-only operation is refused off the root', async ({ request }) => {
    // R11, R13, R14, R17: the edge and core refuse a non-root binding on every root-only operation
    // of the table, every method, before any handler (so no body is needed)
    const owners = new Set([CORE, IDENTITY, ...((await notifyServes(request)) ? [NOTIFY] : [])]);
    const operations = treeOperations().filter(
      (op) => owners.has(op.owner) && op.tree.scope === 'root-only' && op.tenant && !op.pattern.startsWith('/ws/'),
    );
    expect(operations.length, 'the table names root-only operations').toBeGreaterThan(50);
    const misses: string[] = [];
    for (const op of operations) {
      const path = concrete(op.pattern);
      let status: number;
      let code: string | null;
      if (op.base === 'issuer') {
        if (op.method !== 'GET' && op.method !== 'POST') continue;
        ({ status, code } = await issuerCall(request, op.method, path, w().atA.token));
      } else {
        const result = await call(request, w().atA, op.method as Method, path);
        status = result.status;
        code = errorsOf(result)[0]?.code ?? null;
      }
      if (status !== 403 || code !== ORG_NODE_NOT_ENFORCED) {
        misses.push(`${op.method} ${op.pattern} (${op.operationId}): ${status} ${code ?? ''}`);
      }
    }
    expect(misses, 'every root-only operation answers 403 ORG_NODE_NOT_ENFORCED at A').toEqual([]);
  });

  test('the former allow-lists are admitted', async ({ request }) => {
    // R4, R13: what 02 R28, 03 R34 and 08 R10 admitted is reach or self, and still passes
    for (const path of ['/api/me', '/api/me/org-assignments', '/api/me/settings', '/api/ui/manifest', `/api/${w().nodeCol.name}?page[size]=1`]) {
      expectStatus(await call(request, w().atA, 'GET', path), 200);
    }
    const messages = await call(request, w().atA, 'GET', '/api/ui/messages');
    expect(errorsOf(messages)[0]?.code ?? null, 'the message catalog is self').not.toBe(ORG_NODE_NOT_ENFORCED);
    for (const path of ['/device-sessions', `/mfa-factors?filter%5Buser%5D=${claimId(w().person.id)}`]) {
      expect((await issuerCall(request, 'GET', path, w().atA.token)).status, `${path} is the caller's own`).toBe(200);
    }
  });

  test('the open operations are exactly the expected set', () => {
    // R4, C8 (reviewer bot S5): every reach and self entry of the table, no more and no fewer
    const open = treeOperations()
      .filter((op) => op.tree.scope === 'reach' || op.tree.scope === 'self' || op.tree.scope === 'subtree-admin')
      .map((op) => `${op.owner} ${op.method} ${op.pattern}`)
      .sort();
    // spec p9/05 C7, p9/06 R66: once a slice is built, its operations are open too
    const pending = pendingSlices();
    const expected = [
      ...OPEN,
      ...(pending.includes('p9/05') ? [] : OPEN_P905),
      ...(pending.includes('p9/06') ? [] : OPEN_P906),
    ].sort();
    expect(open).toEqual(expected);
  });

  test('the caller\'s own routes admit a non-root binding', async ({ request }) => {
    // C8, §5 Q1 (decided): the caller's own permissions, list views, menus, setting values
    // and push devices are self
    for (const path of ['/api/me/permissions', '/api/me/list-views', '/api/me/ui-menus', '/api/me/setting-values', '/api/me/tokens']) {
      expectStatus(await call(request, w().atA, 'GET', path), 200);
    }
    if (await notifyServes(request)) {
      expectStatus(await call(request, w().atA, 'GET', '/api/notify/push-devices'), 200);
    }
  });

  test('a personal access token minted at a node keeps its binding', async ({ request }) => {
    // R18, §5 Q2 (decided): the PAT carries the assignment it was minted under
    const minted = await call(request, w().atA, 'POST', '/api/me/tokens', {
      data: { type: 'personal-access-tokens', attributes: { name: `acc-p904-${RUN}`, expiresAt: new Date(Date.now() + 86_400_000).toISOString() } },
    });
    expect(minted.status, 'a non-root binding mints its own PAT').toBe(201);
    const resource = resourceOf(minted);
    const pat = asBearer(String(resource.attributes.token), 'PAT minted at A');
    try {
      expectStatus(await call(request, pat, 'GET', `/api/${w().nodeCol.name}?page[size]=1`), 200);
      expectError(await call(request, pat, 'GET', '/api/admin/settings'), 403, ORG_NODE_NOT_ENFORCED);
      expectError(await call(request, pat, 'GET', '/api/profiles'), 403, ORG_NODE_NOT_ENFORCED);
    } finally {
      expectStatus(await call(request, w().atA, 'DELETE', `/api/me/tokens/${resource.id}`), 204);
    }
  });

  test('a path no operation names is refused off the root', async ({ request }) => {
    // R9, R11: no entry is a refusal. A kn-notify path never takes core's record entries (the
    // owner limits a match), and a parameter never matches an underscore segment
    if (await notifyServes(request)) {
      expectError(await call(request, w().atA, 'GET', '/api/notify/no-such-thing'), 403, ORG_NODE_NOT_ENFORCED);
    }
    expectError(await call(request, w().atA, 'GET', `/api/${w().nodeCol.name}/_no-such-thing`), 403, ORG_NODE_NOT_ENFORCED);
  });

  test('a refused write changes nothing', async ({ request }) => {
    // R11 (the edge answers first; core's own refusal is R14's unit tests): a well-formed admin mint of a PAT for the
    // person, from A, is refused, and the person holds no token an admin did not see minted
    const body = {
      data: { type: 'personal-access-tokens', attributes: { name: `acc-p904-admin-${RUN}`, expiresAt: new Date(Date.now() + 86_400_000).toISOString() } },
    };
    expectError(await call(request, w().atA, 'POST', `/api/admin/users/${w().person.id}/tokens`, body), 403, ORG_NODE_NOT_ENFORCED);
    const tokens = resourcesOf(await call(request, admin, 'GET', `/api/admin/users/${w().person.id}/tokens`));
    expect(tokens.map((t) => t.attributes.name)).not.toContain(`acc-p904-admin-${RUN}`);
  });

  test('the root binding is unchanged', async ({ request }) => {
    // R19: a root binding reaches root-only operations as before
    for (const path of ['/api/admin/settings', '/api/tenant-modules', '/api/credentials', '/api/users?page[size]=1']) {
      const result = await call(request, admin, 'GET', path);
      expect(errorsOf(result)[0]?.code ?? null, `${path} at the root`).not.toBe(ORG_NODE_NOT_ENFORCED);
      expect(result.status, `${path} at the root`).toBe(200);
    }
  });
});
