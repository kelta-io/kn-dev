/**
 * The audit log's node and ancestor reads (kn-dev/specs/p9/06-async-and-module-surfaces.md
 * R56–R60; README decision Q2).
 *
 * The world is slice 03's (support/reach.ts): root → A → {A1, A2}, root → B, a person holding System
 * Administrator at A and A1 and signed in at each. Audit events are read by tenant A's admin, at
 * the root (R60).
 */
import { expect, test } from '@playwright/test';

import { ANCESTOR_READ, auditEvent, auditEvents, poll, relatedId, show } from '../support/async';
import { admin, adminSetting, call, checkHeadroom, expectError, expectStatus, isRecord, resourceOf, resourcesOf, RUN, sleep } from '../support/org-tree';
import { buildWorld, recordAt, tearDown, type World } from '../support/reach';
import { issuer, oidcClient, SIGN_IN_WAIT } from '../support/sign-in';
import { forSlice } from '../support/slices';

const SETTING = 'audit.ancestor-reads';

test.describe('P9.06 the audit log at a node', forSlice('p9/06'), () => {
  test.describe.configure({ mode: 'serial' });
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let world: World | undefined;
  const ids: Record<string, string> = {};
  const w = (): World => world as World;

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(240_000);
    await checkHeadroom(request);
    world = await buildWorld(playwright, request, 'au');
    const { tree, nodeCol, upCol } = w();
    for (const [name, node] of [['at-a', tree.a], ['at-a1', tree.a1], ['at-a2', tree.a2]] as const) {
      ids[name] = await recordAt(request, nodeCol, name, node);
    }
    ids['up-at-root'] = await recordAt(request, upCol, 'up-at-root', tree.root);
    ids['up-at-a1'] = await recordAt(request, upCol, 'up-at-a1', tree.a1);
  });

  test.afterAll(async ({ request }) => {
    await tearDown(request, world);
  });

  /** The ancestor-read events of the person since `since` on `collection`. */
  function personsRead(collection: string) {
    return (event: { attributes: Record<string, unknown>; relationships?: Record<string, { data?: unknown }> }): boolean => {
      const details = isRecord(event.attributes.details) ? event.attributes.details : {};
      const actor = event.relationships?.actor?.data;
      return details.collection === collection && isRecord(actor) && actor.id === w().person.id;
    };
  }

  test("an audit event names the actor's node", async ({ request }) => {
    // R56: a token minted at A1 is audited with the person's A1 binding
    const since = new Date(Date.now() - 1000).toISOString();
    const minted = await call(request, w().atA1, 'POST', '/api/me/tokens', {
      data: { type: 'personal-access-tokens', attributes: { name: `acc-p906-${RUN}`, expiresAt: new Date(Date.now() + 86_400_000).toISOString() } },
    });
    expect(minted.status, show(minted)).toBe(201);
    const tokenId = resourceOf(minted).id;
    const event = await auditEvent(request, 'pat.created', since, (row) => row.attributes.targetId === tokenId);
    expect(event, 'pat.created is audited').not.toBeNull();
    expect(relatedId(event!, 'actorOrgNode')).toBe(w().tree.a1);
    const filtered = await call(request, admin, 'GET', `/api/audit-events?filter[actorOrgNode][eq]=${w().tree.a1}&filter[eventType][eq]=pat.created&page[size]=100`);
    expectStatus(filtered, 200);
    expect(resourcesOf(filtered).map((row) => row.id)).toContain(event!.id);
    await call(request, w().atA1, 'DELETE', `/api/me/tokens/${tokenId}`);
  });

  test('an ancestor read is audited', async ({ request }) => {
    // R57: a read at A that returns rows at A1 and A2 (strictly below A) is one event, naming
    // the nodes it reached
    const since = new Date(Date.now() - 1000).toISOString();
    expectStatus(await call(request, w().atA, 'GET', `/api/${w().nodeCol.name}?page[size]=200`), 200);
    const event = await auditEvent(request, ANCESTOR_READ, since, personsRead(w().nodeCol.name));
    expect(event, `${ANCESTOR_READ} for the list at A`).not.toBeNull();
    const details = event!.attributes.details as Record<string, unknown>;
    expect([...(details.nodes as string[])].sort()).toEqual([w().tree.a1, w().tree.a2].sort());
    expect(details).toMatchObject({ nodeCount: 2, rowCount: 2 });
    expect(relatedId(event!, 'actorOrgNode')).toBe(w().tree.a);
  });

  test("a read at the root of a customer's rows is audited", async ({ request }) => {
    // R57, README decision Q2: the provider at the root reading rows below the root is the case
    // the tenant wants on record. The world's collection holds rows at A, A1 and A2 only.
    const since = new Date(Date.now() - 1000).toISOString();
    expectStatus(await call(request, admin, 'GET', `/api/${w().nodeCol.name}?page[size]=200`), 200);
    const event = await auditEvent(request, ANCESTOR_READ, since, (row) => {
      const details = isRecord(row.attributes.details) ? row.attributes.details : {};
      return details.collection === w().nodeCol.name && relatedId(row, 'actorOrgNode') === w().tree.root;
    });
    expect(event, `${ANCESTOR_READ} for the list at the root`).not.toBeNull();
    const details = event!.attributes.details as Record<string, unknown>;
    expect([...(details.nodes as string[])].sort()).toEqual([w().tree.a, w().tree.a1, w().tree.a2].sort());
    expect(details).toMatchObject({ nodeCount: 3, rowCount: 3 });
  });

  test("a read of one's own node is not audited", async ({ request }) => {
    // R57: at A1, the list holds only A1's row; a down-and-up read of the root's row is not below
    const since = new Date(Date.now() - 1000).toISOString();
    expectStatus(await call(request, w().atA1, 'GET', `/api/${w().nodeCol.name}?page[size]=200`), 200);
    expectStatus(await call(request, w().atA1, 'GET', `/api/${w().upCol.name}?page[size]=200`), 200);
    await sleep(3000);
    // Only reads bound at A1: the earlier case's read at A can fall inside `since`.
    const events = (await auditEvents(request, ANCESTOR_READ, since)).filter(
      (event) => relatedId(event, 'actor') === w().person.id && relatedId(event, 'actorOrgNode') === w().tree.a1,
    );
    expect(events.map((event) => JSON.stringify(event.attributes.details))).toEqual([]);
  });

  test('the tenant can turn ancestor-read audits off', async ({ request }) => {
    // R59, §5 Q3: `audit.ancestor-reads` off skips R57
    const valueId = await putTenantValue(request, 'off');
    try {
      // the value reaches readers through ConfigChanged (rule 3): wait until it is served
      await poll(
        async () => (await adminSetting(request, admin, SETTING)).resource.attributes.value,
        (value) => value === 'off',
      );
      const since = new Date(Date.now() - 1000).toISOString();
      expectStatus(await call(request, w().atA, 'GET', `/api/${w().nodeCol.name}?page[size]=200`), 200);
      await sleep(3000);
      const events = (await auditEvents(request, ANCESTOR_READ, since)).filter((event) => relatedId(event, 'actor') === w().person.id);
      expect(events).toEqual([]);
    } finally {
      await call(request, admin, 'DELETE', `/api/admin/setting-values/${valueId}`);
    }
  });

  /** Stores the tenant value of the setting (PATCH a leftover value, else POST); returns its id. */
  async function putTenantValue(request: Parameters<typeof call>[0], value: string): Promise<string> {
    const listed = await call(request, admin, 'GET', `/api/admin/setting-values?filter%5Bkey%5D=${encodeURIComponent(SETTING)}`);
    expectStatus(listed, 200);
    const stored = resourcesOf(listed).find((row) => row.attributes.key === SETTING && row.attributes.scope === 'tenant');
    if (stored !== undefined) {
      const patched = await call(request, admin, 'PATCH', `/api/admin/setting-values/${stored.id}`, {
        data: { type: 'setting-values', id: stored.id, attributes: { value } },
      });
      expect(patched.status, show(patched)).toBe(200);
      return stored.id;
    }
    const created = await call(request, admin, 'POST', '/api/admin/setting-values', {
      data: { type: 'setting-values', attributes: { key: SETTING, scope: 'tenant', value } },
    });
    expect(created.status, show(created)).toBe(201);
    return resourceOf(created).id;
  }

  test('audit events stay at the root', async ({ request }) => {
    // R60: audit-events is a root collection, refused off the root
    expectError(await call(request, w().atA, 'GET', '/api/audit-events?page[size]=1'), 403, 'ORG_NODE_NOT_ENFORCED');
    expectStatus(await call(request, admin, 'GET', '/api/audit-events?page[size]=1'), 200);
  });
});
