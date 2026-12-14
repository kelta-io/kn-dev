/**
 * P9.12 — offboarding: start, freeze, export, confirm, purge and tombstones (spec:
 * kn-dev/specs/p9/12-node-lifecycle.md → R22–R56). Kelta Next suite, black-box, as tenant A's
 * admin (a root binding holding OFFBOARD_ORG_NODES through System Administrator, R22).
 *
 * The world: A2 (customer) with a department D below it, records at A2, D, A1 and B, a user who
 * holds an assignment only at D ("owned"), one who holds one at D and one at B ("shared"), a node
 * value and an externalKey at A2. A2 is offboarded twice: the first is cancelled while its purge is
 * scheduled, the second is purged. The cases run in order.
 *
 * Environment: support/org-tree.ts. TENANT_B_* and MEMBER_TOKEN are optional; kn-files is
 * optional (the attachment case skips without it). The tenant's purge delay is set to 1 hour,
 * then 0, and put back afterwards (ALLOW_MUTATION is not needed: it is the tenant's own setting).
 */
import { test, expect } from '@playwright/test';

import { BRAND_NAME, setNodeValue } from '../support/branding';
import { downloadLink, filesServed, listAttachments, storedAttachment } from '../support/async';
import {
  admin,
  call,
  checkHeadroom,
  cleanUp,
  createNode,
  deleteNode,
  expectError,
  expectStatus,
  getNode,
  member,
  nodeDocument,
  ownTenantId,
  patchNode,
  postNode,
  resourceOf,
  resourcesOf,
  RUN,
  shapeTypes,
  tenantB,
  type Client,
} from '../support/org-tree';
import {
  exportRows,
  fetchBytes,
  idsOf,
  manifestOf,
  metaOf,
  offboard,
  OFFBOARDINGS,
  offboardingIn,
  patchOffboarding,
  PURGE_DELAY,
  putBack,
  setOwnTenantValue,
  sha256,
  show,
  startOffboarding,
  TOMBSTONES,
} from '../support/lifecycle';
import { ADMIN_PROFILE, buildTree, clientFor, createCollection, deleteCollection, patchRecord, postRecord, recordAt, toNode, toRecord, type Collection, type Tree } from '../support/reach';
import { assign, assignmentsOf, createUser, issuer, newPerson, oidcClient, postAssignment, profileIdOf, relatedId, retire } from '../support/sign-in';
import { forSlice } from '../support/slices';

interface World {
  readonly tree: Tree;
  readonly d: string;
  readonly col: Collection;
  readonly rA2: string;
  readonly rD: string;
  readonly rA1: string;
  readonly rB: string;
  /** Deleted at D before the offboarding: its history is purged too (R44). */
  readonly rGone: string;
  readonly owned: { id: string; email: string };
  readonly shared: { id: string; email: string };
  readonly sharedAtB: string;
  readonly externalKey: string;
  /** The attachment of rA2, when kn-files serves the tenant. */
  readonly attachment: string | null;
  /** A second System Administrator at the root, signed in (needs OIDC_*): not the requester. */
  readonly other: Client | null;
  readonly otherUser: string | null;
}

test.describe.serial('P9.12 offboarding', forSlice('p9/12'), () => {
  let world: World | undefined;
  let delayBefore: { id: string; value: unknown } | null = null;
  let first = '';
  let second = '';
  const extraNodes: string[] = [];

  const w = (): World => {
    if (world === undefined) throw new Error('world not built');
    return world;
  };

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(240_000);
    await checkHeadroom(request);
    const tree = await buildTree(request, 'p912o');
    const shape = shapeTypes('p912o');
    const d = await createNode(request, admin, `D p912o ${RUN}`, shape.department, tree.a2);
    const externalKey = `acc-p912o-${RUN}`;
    expectStatus(await patchNode(request, admin, tree.a2, { externalKey }), 200);
    const col = await createCollection(request, 'p912_off', { trackHistory: true });
    const rA2 = await recordAt(request, col, `rA2 ${RUN}`, tree.a2);
    const rDCreated = await postRecord(request, admin, col, `rD ${RUN}`, toNode(d));
    expect(rDCreated.status, show(rDCreated)).toBe(201);
    const rD = resourceOf(rDCreated).id;
    // A reference inside the subtree (A2 to its descendant D) blocks nothing. In a `down`
    // collection a reference points at or below its record's node (p9/03 R28).
    expectStatus(await patchRecord(request, admin, col, rA2, {}, toRecord(col, rD)), 200);
    const rA1 = await recordAt(request, col, `rA1 ${RUN}`, tree.a1);
    // rB, at A (A2's parent, outside the subtree), points into it: the purge's blocker (R39). A
    // reference points into its record's own reach only (p9/03 R28), so it sits at an ancestor.
    const rBCreated = await postRecord(request, admin, col, `rB ${RUN}`, { ...toNode(tree.a), ...toRecord(col, rA2) });
    expect(rBCreated.status, show(rBCreated)).toBe(201);
    const rB = resourceOf(rBCreated).id;
    const rGone = await recordAt(request, col, `rGone ${RUN}`, d);
    expectStatus(await patchRecord(request, admin, col, rGone, { name: `rGone changed ${RUN}` }), 200);
    expectStatus(await call(request, admin, 'DELETE', `/api/${col.name}/${rGone}`), 204);
    await setNodeValue(request, BRAND_NAME, tree.a2, `Brand ${RUN}`);
    const profile = await profileIdOf(request, 'Standard User');
    const owned = await createUser(request, null);
    await assign(request, owned.id, d, profile);
    const shared = await createUser(request, null);
    await assign(request, shared.id, d, profile);
    const sharedAtB = await assign(request, shared.id, tree.b, profile);
    const attachment = (await filesServed(request, col, rA2)) ? await storedAttachment(request, col, rA2) : null;
    let other: Client | null = null;
    let otherUser: string | null = null;
    if (issuer !== null && oidcClient !== null) {
      const person = await newPerson(playwright, request, null);
      otherUser = person.id;
      const atRoot = await assign(request, person.id, tree.root, await profileIdOf(request, ADMIN_PROFILE));
      other = await clientFor(playwright, request, person, atRoot, 'second admin at the root');
    }
    delayBefore = await setOwnTenantValue(request, PURGE_DELAY, 1);
    world = { tree, d, col, rA2, rD, rA1, rB, rGone, owned, shared, sharedAtB, externalKey, attachment, other, otherUser };
  });

  test.afterAll(async ({ request }) => {
    test.setTimeout(240_000);
    await putBack(request, PURGE_DELAY, delayBefore);
    if (world === undefined) return;
    const { tree, col } = world;
    // A purge that did not happen leaves A2 frozen: cancel it so the world can be removed.
    for (const id of [first, second]) {
      if (id !== '') await patchOffboarding(request, admin, id, { status: 'CANCELLED' });
    }
    // A purged world's owned user is ANONYMIZED, which takes no status write (p1/06 R18).
    const users = [world.shared.id, ...(world.otherUser === null ? [] : [world.otherUser])];
    const owned = await call(request, admin, 'GET', `/api/users/${world.owned.id}`);
    if (owned.status === 200 && resourceOf(owned).attributes.status !== 'ANONYMIZED') users.push(world.owned.id);
    await retire(request, users);
    for (const id of [world.rB, world.rA2, world.rD, world.rA1]) await call(request, admin, 'DELETE', `/api/${col.name}/${id}`);
    const values = resourcesOf(await call(request, admin, 'GET', `/api/admin/setting-values?filter[orgNodeId]=${tree.a2}`));
    for (const row of values) await call(request, admin, 'DELETE', `/api/admin/setting-values/${row.id}`);
    for (const node of [...extraNodes, world.d]) await deleteNode(request, admin, node);
    await deleteCollection(request, col);
    await cleanUp(request, admin, [tree.a1, tree.a2, tree.a, tree.b], tree.types);
  });

  test('only a root holder of OFFBOARD_ORG_NODES offboards', async ({ request }) => {
    // R22 (a node admin's 403 ORG_NODE_NOT_ENFORCED is in provisioning.spec.ts)
    test.skip(member === null, 'needs MEMBER_TOKEN');
    if (member === null) return;
    expect((await startOffboarding(request, member, w().tree.a2)).status).toBe(403);
  });

  test('an offboarding needs a suspended node that is not the root', async ({ request }) => {
    // R23
    expectError(await startOffboarding(request, admin, w().tree.a2), 409, 'ORG_NODE_NOT_SUSPENDED');
    expectError(await startOffboarding(request, admin, await ownTenantId(request, admin)), 409, 'ORG_NODE_ROOT');
    expectStatus(await patchNode(request, admin, w().tree.a2, { status: 'SUSPENDED' }), 200);
    first = await offboard(request, w().tree.a2);
    // R24: frozen by a column; the status stays SUSPENDED
    const frozen = resourceOf(await getNode(request, admin, w().tree.a2));
    expect(frozen.attributes.status).toBe('SUSPENDED');
    expect(relatedId(frozen, 'offboarding')).toBe(first);
    expectError(await startOffboarding(request, admin, w().tree.a2), 409, 'ORG_NODE_OFFBOARDING');
    expectError(await startOffboarding(request, admin, w().d), 409, 'ORG_NODE_OFFBOARDING');
    expectError(await startOffboarding(request, admin, w().tree.a), 409, 'ORG_NODE_OFFBOARDING');
  });

  test('an offboarding freezes its subtree', async ({ request }) => {
    const { tree, d, col } = w();
    // R25: records, for the root binding too
    expectError(await postRecord(request, admin, col, `New ${RUN}`, toNode(d)), 409, 'ORG_NODE_OFFBOARDING', '/data/relationships/orgNode');
    expectError(await patchRecord(request, admin, col, w().rA2, { name: 'Changed' }), 409, 'ORG_NODE_OFFBOARDING');
    expectError(await patchRecord(request, admin, col, w().rA1, {}, toNode(tree.a2)), 409, 'ORG_NODE_OFFBOARDING', '/data/relationships/orgNode');
    expectError(await patchRecord(request, admin, col, w().rD, {}, toNode(tree.a1)), 409, 'ORG_NODE_OFFBOARDING');
    expectError(await patchRecord(request, admin, col, w().rA1, {}, toRecord(col, w().rD)), 409, 'ORG_NODE_OFFBOARDING', '/data/relationships/ref');
    expectError(await call(request, admin, 'DELETE', `/api/${col.name}/${w().rD}`), 409, 'ORG_NODE_OFFBOARDING');
    // R24, R26: nodes, assignments, node values
    expectError(await patchNode(request, admin, tree.a2, { status: 'ACTIVE' }), 409, 'ORG_NODE_OFFBOARDING', '/data/attributes/status');
    expectError(await patchNode(request, admin, d, { name: `Renamed ${RUN}` }), 409, 'ORG_NODE_OFFBOARDING');
    expectError(await postNode(request, admin, `Child ${RUN}`, shapeTypes('p912o').department, d), 409, 'ORG_NODE_OFFBOARDING');
    expectError(await patchNode(request, admin, tree.a2, {}, tree.b), 409, 'ORG_NODE_OFFBOARDING');
    const profile = await profileIdOf(request, 'Standard User');
    expectError(await postAssignment(request, admin, w().shared.id, tree.a2, profile), 409, 'ORG_NODE_OFFBOARDING');
    const value = await call(request, admin, 'POST', '/api/admin/setting-values', {
      data: { type: 'setting-values', attributes: { key: BRAND_NAME, scope: 'org-node', value: 'x' }, relationships: { orgNodeId: { data: { type: 'org-nodes', id: d } } } },
    });
    expectError(value, 409, 'ORG_NODE_OFFBOARDING');
    // Outside the subtree, writes go on
    expectStatus(await patchRecord(request, admin, col, w().rA1, { name: `rA1 ${RUN}` }), 200);
  });

  test('the export holds the subtree and nothing else', async ({ request }) => {
    // R30–R33
    const row = await offboardingIn(request, first, ['EXPORTED', 'EXPORT_FAILED']);
    expect(row.attributes.status, JSON.stringify(row.attributes)).toBe('EXPORTED');
    const manifest = await manifestOf(request, admin, first);
    expect(manifest.body.formatVersion).toBe(1);
    expect(manifest.body.complete).toBe(true);
    expect(idsOf(await exportRows(request, admin, first, manifest, 'nodes'))).toEqual([w().tree.a2, w().d].sort());
    const records = idsOf(await exportRows(request, admin, first, manifest, `records/${w().col.name}/`));
    expect(records).toEqual([w().rA2, w().rD].sort());
    const userIds = idsOf(await exportRows(request, admin, first, manifest, 'users'));
    expect(userIds).toEqual(expect.arrayContaining([w().owned.id, w().shared.id]));
    const settings = await exportRows(request, admin, first, manifest, 'settings');
    expect(settings.map((s) => (s.attributes as { key?: string } | undefined)?.key)).toContain(BRAND_NAME);
    const assignments = await exportRows(request, admin, first, manifest, 'assignments');
    expect(assignments.map((a) => String(a.id))).not.toContain(w().sharedAtB);
    // rB (at A) points at rA2: listed as a blocker
    expect(JSON.stringify(manifest.body.blockers)).toContain(w().col.name);
  });

  test('only the requester fetches the export', async ({ request }) => {
    // R35
    const manifest = await fetchBytes(request, admin, `/api/${OFFBOARDINGS}/${first}/export/manifest`);
    expect(manifest.headers['cache-control']).toContain('no-store');
    expect(manifest.headers['content-disposition']).toContain('attachment');
    const other = w().other;
    if (other !== null) {
      expect((await fetchBytes(request, other, `/api/${OFFBOARDINGS}/${first}/export/manifest`)).status).toBe(404);
      expect((await fetchBytes(request, other, `/api/${OFFBOARDINGS}/${first}/export/parts/1`)).status).toBe(404);
    }
    if (tenantB !== null) {
      expect((await fetchBytes(request, tenantB, `/api/${OFFBOARDINGS}/${first}/export/manifest`)).status).toBe(404);
    }
    if (member !== null) {
      expect([403, 404]).toContain((await fetchBytes(request, member, `/api/${OFFBOARDINGS}/${first}/export/manifest`)).status);
    }
  });

  test('offboardings are listed without their files', async ({ request }) => {
    // R29
    const listed = resourcesOf(await call(request, admin, 'GET', `/api/${OFFBOARDINGS}?page[size]=200`));
    const row = listed.find((r) => r.id === first);
    expect(row, 'the offboarding is listed').toBeDefined();
    expect(relatedId(row!, 'orgNode')).toBe(w().tree.a2);
    expect(JSON.stringify(row!.attributes)).not.toMatch(/sha256|parts/i);
  });

  test('a reference from outside blocks the purge until it is removed', async ({ request }) => {
    // R39
    const manifest = await manifestOf(request, admin, first);
    const blocked = await patchOffboarding(request, admin, first, { status: 'PURGE_SCHEDULED', confirmExportSha256: sha256(manifest.bytes) });
    expectError(blocked, 409, 'ORG_NODE_PURGE_BLOCKED');
    expect(JSON.stringify(metaOf(blocked).blockers)).toContain('reference');
    // Clearing a reference into the subtree names nothing in it: allowed
    expectStatus(await patchRecord(request, admin, w().col, w().rB, {}, { ref: { data: null } }), 200);
  });

  test("a purge needs the fetched manifest's digest", async ({ request }) => {
    // R39, R40, R28
    expectError(
      await patchOffboarding(request, admin, first, { status: 'PURGE_SCHEDULED', confirmExportSha256: '0'.repeat(64) }),
      400,
      'exportNotConfirmed',
      '/data/attributes/confirmExportSha256',
    );
    const manifest = await manifestOf(request, admin, first);
    const other = w().other;
    if (other !== null) {
      const refused = await patchOffboarding(request, other, first, { status: 'PURGE_SCHEDULED', confirmExportSha256: sha256(manifest.bytes) });
      expectError(refused, 403, 'FORBIDDEN');
      expect(metaOf(refused).reason).toBe('requester');
    }
    const scheduled = await patchOffboarding(request, admin, first, { status: 'PURGE_SCHEDULED', confirmExportSha256: sha256(manifest.bytes) });
    expect(scheduled.status, show(scheduled)).toBe(200);
    expect(resourceOf(scheduled).attributes.status).toBe('PURGE_SCHEDULED');
    expect(Date.parse(String(resourceOf(scheduled).attributes.notBefore))).toBeGreaterThan(Date.now() + 30 * 60_000);
    // Cancel in the grace period: unfrozen, back to SUSPENDED, export gone
    const cancelled = await patchOffboarding(request, admin, first, { status: 'CANCELLED' });
    expect(cancelled.status, show(cancelled)).toBe(200);
    const unfrozen = resourceOf(await getNode(request, admin, w().tree.a2));
    expect(unfrozen.attributes.status).toBe('SUSPENDED');
    expect(relatedId(unfrozen, 'offboarding')).toBeNull();
    expect((await fetchBytes(request, admin, `/api/${OFFBOARDINGS}/${first}/export/manifest`)).status).toBe(404);
    expectStatus(await patchRecord(request, admin, w().col, w().rA2, { name: `rA2 ${RUN}` }), 200);
    expectError(await patchOffboarding(request, admin, first, { status: 'EXPORTING' }), 409, 'INVALID_STATUS_TRANSITION');
    first = '';
  });

  test('a purge erases the subtree and leaves tombstones', async ({ request }) => {
    test.setTimeout(300_000);
    const { tree, d, col } = w();
    second = await offboard(request, tree.a2);
    await offboardingIn(request, second, ['EXPORTED']);
    const manifest = await manifestOf(request, admin, second);
    await setOwnTenantValue(request, PURGE_DELAY, 0);
    const scheduled = await patchOffboarding(request, admin, second, { status: 'PURGE_SCHEDULED', confirmExportSha256: sha256(manifest.bytes) });
    expect(scheduled.status, show(scheduled)).toBe(200);
    const purged = await offboardingIn(request, second, ['PURGED', 'PURGE_BLOCKED']);
    expect(purged.attributes.status, JSON.stringify(purged.attributes)).toBe('PURGED');

    // R43, R51: the subtree's records and nodes are gone; R42: so is their history
    expect((await call(request, admin, 'GET', `/api/${col.name}/${w().rA2}`)).status).toBe(404);
    expect((await call(request, admin, 'GET', `/api/${col.name}/${w().rD}`)).status).toBe(404);
    expect((await getNode(request, admin, tree.a2)).status).toBe(404);
    expect((await getNode(request, admin, d)).status).toBe(404);
    const versions = await call(request, admin, 'GET', `/api/${col.name}/_history?filter[recordId][eq]=${w().rA2}`);
    expectStatus(versions, 200);
    expect(resourcesOf(versions)).toEqual([]);
    // R44: a record deleted at D before the offboarding leaves no history either
    const gone = await call(request, admin, 'GET', `/api/${col.name}/_history?filter[recordId][eq]=${w().rGone}`);
    expectStatus(gone, 200);
    expect(resourcesOf(gone)).toEqual([]);
    // R52: the rest stays
    expectStatus(await call(request, admin, 'GET', `/api/${col.name}/${w().rA1}`), 200);
    expectStatus(await call(request, admin, 'GET', `/api/${col.name}/${w().rB}`), 200);
    expectStatus(await getNode(request, admin, tree.a), 200);
    // R48, R49: the owned user is anonymized; the shared user keeps its account and B
    const owned = resourceOf(await call(request, admin, 'GET', `/api/users/${w().owned.id}`));
    expect(owned.attributes.status).toBe('ANONYMIZED');
    expect(owned.attributes.email ?? null).toBeNull();
    const shared = resourceOf(await call(request, admin, 'GET', `/api/users/${w().shared.id}`));
    expect(shared.attributes.status).not.toBe('ANONYMIZED');
    expect((await assignmentsOf(request, w().shared.id)).map((a) => a.id)).toEqual([w().sharedAtB]);
    // R53: tombstones keep the externalKey, not the name; the key is free again
    const stone = await call(request, admin, 'GET', `/api/${TOMBSTONES}/${tree.a2}`);
    expectStatus(stone, 200);
    expect(resourceOf(stone).attributes.externalKey).toBe(w().externalKey);
    expect(resourceOf(stone).attributes.name).toBeUndefined();
    expectStatus(await call(request, admin, 'GET', `/api/${TOMBSTONES}/${d}`), 200);
    const reuse = await call(request, admin, 'POST', '/api/org-nodes', nodeDocument(`Reuse ${RUN}`, shapeTypes('p912o').customer, tree.a, { externalKey: w().externalKey }));
    expect(reuse.status, show(reuse)).toBe(201);
    extraNodes.push(resourceOf(reuse).id);
    // R37: the export outlives the purge
    expect((await fetchBytes(request, admin, `/api/${OFFBOARDINGS}/${second}/export/manifest`)).status).toBe(200);
  });

  test('attachments are held for the export, then erased', async ({ request }) => {
    // R36, R37, R47
    const attachment = w().attachment;
    test.skip(attachment === null, 'needs kn-files in the tenant');
    if (attachment === null) return;
    const held = await listAttachments(request, admin, w().col, w().rA2);
    expectStatus(held, 200);
    expect(resourcesOf(held).map((row) => row.id)).toEqual([attachment]);
    const other = w().other;
    if (other !== null) {
      const seen = await listAttachments(request, other, w().col, w().rA2);
      expect(seen.status === 200 ? resourcesOf(seen).map((row) => row.id) : []).not.toContain(attachment);
      expect((await downloadLink(request, other, attachment)).status).toBeGreaterThanOrEqual(400);
      expect((await call(request, other, 'DELETE', `/api/${OFFBOARDINGS}/${second}/export`)).status).toBe(404);
    }
    // The requester still downloads it. The presigned link, issued just before the erase, lets the
    // case look at the stored object itself afterwards, until the link expires.
    const issued = await downloadLink(request, admin, attachment);
    expect([200, 201], `download link: ${issued.status}`).toContain(issued.status);
    const url = String(resourceOf(issued).attributes.url);
    const expiresAt = Date.parse(String(resourceOf(issued).attributes.expiresAt));
    expect((await request.fetch(url, { failOnStatusCode: false, maxRedirects: 0 })).status()).toBe(200);
    expectStatus(await call(request, admin, 'DELETE', `/api/${OFFBOARDINGS}/${second}/export`), 204);
    expect((await fetchBytes(request, admin, `/api/${OFFBOARDINGS}/${second}/export/manifest`)).status).toBe(404);
    // kn-files erases on records.erased: the stored object is gone, not merely unreachable through
    // kn-files (whose parent check now fails either way). The link was signed before the erase.
    const deadline = Math.min(Date.now() + 60_000, expiresAt - 2_000);
    let status = 200;
    while (Date.now() < deadline && status === 200) {
      status = (await request.fetch(url, { failOnStatusCode: false, maxRedirects: 0 })).status();
      if (status === 200) await new Promise((resolve) => setTimeout(resolve, 1000));
    }
    expect(status, 'the held object is erased').toBe(404);
  });

  test('another tenant sees none of it', async ({ request }) => {
    // R56
    test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    if (tenantB === null) return;
    expect((await call(request, tenantB, 'GET', `/api/${OFFBOARDINGS}/${second}`)).status).toBe(404);
    expect((await call(request, tenantB, 'GET', `/api/${TOMBSTONES}/${w().tree.a2}`)).status).toBe(404);
    expectError(await startOffboarding(request, tenantB, w().tree.a1), 400, 'reference', '/data/relationships/orgNode');
  });
});
