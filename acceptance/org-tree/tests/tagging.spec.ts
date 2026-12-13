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
import { asBearer, issuer, issuerCall, oidcClient, SIGN_IN_WAIT } from '../support/sign-in';
import { forSlice } from '../support/slices';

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
const NOBODY = '00000000-0000-7000-8000-000000000000';

/** The owners the sweep calls directly: the platform services every stack runs. */
const SWEPT_OWNERS = new Set(['kn-core', 'kn-identity', 'kn-notify']);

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

  /** The pattern with every `{name}` filled: the fixture's collection, else an id that names nothing. */
  function concrete(pattern: string): string {
    return pattern.replace(/\{([^}]+)\}/g, (_, name: string) => (name === 'collection' ? w().nodeCol.name : NOBODY));
  }

  test('every root-only operation is refused off the root', async ({ request }) => {
    // R11, R13, R14, R17: the edge and core refuse a non-root binding on every root-only operation
    // of the table, every method, before any handler (so no body is needed)
    const operations = treeOperations().filter(
      (op) => SWEPT_OWNERS.has(op.owner) && op.tree.scope === 'root-only' && op.tenant && !op.pattern.startsWith('/ws/'),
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
    for (const path of ['/device-sessions', `/mfa-factors?filter%5Buser%5D=${w().person.id}`]) {
      expect((await issuerCall(request, 'GET', path, w().atA.token)).status, `${path} is the caller's own`).toBe(200);
    }
    // every reach and self entry of the table is one of these shapes or Q1's, never a root-only one
    const open = treeOperations().filter((op) => ['reach', 'self'].includes(op.tree.scope));
    for (const op of open) {
      expect(['kn-core', 'kn-identity', 'kn-notify'], `${op.operationId} is served by a platform owner`).toContain(op.owner);
    }
  });

  test('the caller\'s own routes admit a non-root binding', async ({ request }) => {
    // C8, §5 Q1 as recommended: the caller's own permissions, list views, menus, setting values
    // and push devices are self
    for (const path of ['/api/me/permissions', '/api/me/list-views', '/api/me/ui-menus', '/api/me/setting-values', '/api/me/tokens']) {
      expectStatus(await call(request, w().atA, 'GET', path), 200);
    }
    // kn-notify is optional in a stack: whatever it answers, the tree does not refuse it
    const devices = await call(request, w().atA, 'GET', '/api/notify/push-devices');
    expect(errorsOf(devices)[0]?.code ?? null, 'push devices are self').not.toBe(ORG_NODE_NOT_ENFORCED);
  });

  test('a personal access token minted at a node keeps its binding', async ({ request }) => {
    // R18, §5 Q2 as recommended: the PAT carries the assignment it was minted under
    const minted = await call(request, w().atA, 'POST', '/api/me/tokens', {
      data: { type: 'personal-access-tokens', attributes: { name: `acc-p904-${RUN}`, expiresAt: new Date(Date.now() + 86_400_000).toISOString() } },
    });
    expect(minted.status, 'a non-root binding mints its own PAT').toBe(201);
    const resource = resourceOf(minted);
    const pat = asBearer(String(resource.attributes.token), 'PAT minted at A');
    try {
      expectStatus(await call(request, pat, 'GET', `/api/${w().nodeCol.name}?page[size]=1`), 200);
      expectError(await call(request, pat, 'GET', '/api/admin/settings'), 403, ORG_NODE_NOT_ENFORCED);
      expectError(await call(request, pat, 'GET', '/api/users'), 403, ORG_NODE_NOT_ENFORCED);
    } finally {
      expectStatus(await call(request, w().atA, 'DELETE', `/api/me/tokens/${resource.id}`), 204);
    }
  });

  test('a path no operation names is refused off the root', async ({ request }) => {
    // R9, R11: no entry is a refusal. A kn-notify path never takes core's record entries (the
    // owner limits a match), and a parameter never matches an underscore segment
    expectError(await call(request, w().atA, 'GET', '/api/notify/no-such-thing'), 403, ORG_NODE_NOT_ENFORCED);
    expectError(await call(request, w().atA, 'GET', `/api/${w().nodeCol.name}/_no-such-thing`), 403, ORG_NODE_NOT_ENFORCED);
  });

  test('a refused write changes nothing', async ({ request }) => {
    // R14: the refusal comes before any handler. A well-formed admin mint of a PAT for the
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
