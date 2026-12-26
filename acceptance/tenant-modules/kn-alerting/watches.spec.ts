/**
 * kn-alerting, the watch model and member watches (kn-dev specs/p6/01-alerting-watches.md §6).
 *
 * The platform admin registers kn-alerting through the module fixture's proxy and tenant A's admin
 * installs it in `beforeAll`; `afterAll` uninstalls it with `removeData` (spec C15). The cases skip
 * without `KN_ALERTING_URL` and `PLATFORM_*`, and until slice p6/01 is built. They run in order
 * on one worker and share the install.
 *
 * Callers (spec §6): `MEMBER_A`, `MEMBER_B` (portal members with PATs on a profile with C10's member
 * grants), `STAFF` (an `INTERNAL` user holding `VIEW_ALL_DATA` and read on the collections) and
 * tenant A's admin (System Administrator, which holds `MODIFY_ALL_DATA`). A quota case makes its
 * own member, so its count starts at zero.
 *
 * The C9 cases serve small test packages from the module fixture, not kn-alerting: one rule on a
 * collection the package does not create, and two versions of a package whose rule is its own.
 *
 * Status (2026-11-19): written with the slice, not yet run against a stack.
 */
import type { APIRequestContext } from '@playwright/test';

import { admin, call, errorsOf, expectError, isRecord, need, platformAdmin, resourceOf, show, tenantB, type Client, type Resource } from '../support/api';
import {
  ALERTS,
  COLLECTIONS,
  DATES_RULE,
  DELIVERIES,
  MEMBER_GRANTS,
  PAGE_GRANTS,
  READ,
  SLOTS,
  TARGETS,
  VERSIONS,
  WATCHES,
  admitted,
  alertingUnavailable,
  applyOf,
  awaitActive,
  blockersOf,
  callWithHeaders,
  deactivate,
  collectionId,
  dropRow,
  fixtureModuleId,
  grantOn,
  install,
  listed,
  newTarget,
  newWatch,
  patchRecord,
  planAndApply,
  planAttributes,
  planOf,
  postTarget,
  postWatch,
  profileWith,
  proxyAlerting,
  recordsFile,
  registerVersion,
  relatedId,
  serveTestPackage,
  toTarget,
  toUser,
  uninstallQuietly,
  userOn,
  watchCap,
  type Caller,
} from '../support/alerting';
import { browserConfigured, portalConfigured, portalUser, signIn, signInPortal, test, uiPath } from '../support/browser';
import { forSlice } from '../support/slices';
import { expect } from '../support/test';
import { packagePrefix, packagePrefixes } from '../../support/package-prefix';

test.describe('kn-alerting: watches (spec p6/01)', forSlice('p6/01'), () => {
  test.describe.configure({ mode: 'serial' });

  let context: APIRequestContext | null = null;
  let versionId: string | null = null;
  let moduleVersion = '';
  let installId: string | null = null;
  let memberProfile = '';
  let memberA: Caller;
  let memberB: Caller;
  let staff: Caller;
  const users: string[] = [];

  test.beforeAll(async ({ playwright, moduleFixture }) => {
    const why = alertingUnavailable(platformAdmin);
    test.skip(why !== null, why ?? '');
    test.setTimeout(240_000);
    context = await playwright.request.newContext();
    versionId = await registerVersion(context, platformAdmin as Client, proxyAlerting(moduleFixture));
    const registered = await call(context, platformAdmin as Client, 'GET', `/api/admin/module-versions/${versionId}`);
    expect(registered.status, show(registered)).toBe(200);
    moduleVersion = String(resourceOf(registered).attributes.version);
    expect(['0.2.3', '0.3.0'], 'review the exact consent of a new pin').toContain(moduleVersion);
    installId = await install(context, admin, versionId);
    memberProfile = await profileWith(context, MEMBER_GRANTS);
    memberA = await userOn(context, memberProfile, 'PORTAL', 'member A');
    memberB = await userOn(context, memberProfile, 'PORTAL', 'member B');
    const staffProfile = await profileWith(
      context,
      Object.fromEntries(COLLECTIONS.map((name) => [name, READ])),
      ['VIEW_ALL_DATA'],
    );
    staff = await userOn(context, staffProfile, 'INTERNAL', 'staff');
    users.push(memberA.userId, memberB.userId, staff.userId);
    for (const caller of [memberA, memberB, staff]) await admitted(context, caller.client, `/api/${WATCHES}?page[size]=1`);
  });

  test.afterAll(async () => {
    if (context === null) return;
    for (const user of users) await deactivate(context, user);
    await uninstallQuietly(context, admin, installId, true);
    if (platformAdmin !== null && versionId !== null) await call(context, platformAdmin, 'DELETE', `/api/admin/module-versions/${versionId}`);
    await context.dispose();
  });

  /** A fresh portal member on the member profile. */
  async function freshMember(request: APIRequestContext): Promise<Caller> {
    const made = await userOn(request, memberProfile, 'PORTAL', 'member C');
    users.push(made.userId);
    await admitted(request, made.client, `/api/${WATCHES}?page[size]=1`);
    return made;
  }

  // -------------------------------------------------------------------------------------------
  // C1: the install
  // -------------------------------------------------------------------------------------------

  test("the install plan creates the five collections, and its consent asks for exactly p6/02's grants, job and route", async ({ request }) => {
    // Spec p6/01 C1 as widened by p6/02 C1 (the version under test is p6/02's): object grants on
    // the five collections and `users`, `users` cut to `email`, `status` and `locale`, the
    // `fan-out` job, the `observation-batches` route behind KN_ALERTING__INGEST, no credential.
    need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN: tenant A already has kn-alerting installed');
    const client = tenantB as Client;
    const plan = await planOf(request, client, { operation: 'install', versionId: versionId as string });
    const attributes = planAttributes(plan);
    expect(blockersOf(plan), show(plan)).toEqual([]);
    const text = JSON.stringify(attributes.package);
    const winsBuilt = moduleVersion === '0.3.0';
    for (const name of [...COLLECTIONS, ...(winsBuilt ? ['kn_alerting_wins', 'kn_alerting_target_catalog'] : [])]) expect(text, `the plan creates ${name}`).toContain(name);
    const consent = isRecord(attributes.consent) ? attributes.consent : {};
    const grants = isRecord(consent.grants) ? consent.grants : {};
    const objects = Array.isArray(grants.objects) ? grants.objects.filter(isRecord) : [];
    expect(
      objects.map((o) => ({ collection: o.collection, actions: o.actions })),
      show(plan),
    ).toEqual([
      { collection: 'kn_alerting_targets', actions: winsBuilt ? ['read', 'create'] : ['read'] },
      { collection: 'kn_alerting_watches', actions: ['read'] },
      { collection: 'kn_alerting_slots', actions: ['read', 'create', 'edit'] },
      { collection: 'kn_alerting_alerts', actions: ['read', 'create', 'edit'] },
      { collection: 'kn_alerting_deliveries', actions: ['read', 'create', 'edit'] },
      { collection: 'users', actions: ['read'] },
      ...(winsBuilt ? [
        { collection: 'kn_alerting_wins', actions: ['read', 'create', 'edit'] },
        { collection: 'kn_alerting_target_catalog', actions: ['read'] },
      ] : []),
    ]);
    const fields = Array.isArray(grants.fields) ? grants.fields.filter(isRecord) : [];
    const shown = fields.filter((f) => f.collection === 'users' && f.visibility !== 'HIDDEN').map((f) => f.field);
    expect(shown, 'no users field is granted beyond the default').toEqual([]);
    const hidden = new Set(fields.filter((f) => f.collection === 'users' && f.visibility === 'HIDDEN').map((f) => f.field));
    for (const kept of ['email', 'status', 'locale']) expect(hidden.has(kept), `users.${kept} stays visible`).toBe(false);
    const capabilities = Array.isArray(consent.capabilities) ? consent.capabilities.filter(isRecord) : [];
    expect(
      capabilities.map((c) => ({ kind: c.kind, key: c.key, permission: c.permission })),
      show(plan),
    ).toEqual([
      { kind: 'job', key: 'fan-out', permission: undefined },
      { kind: 'route', key: 'observation-batches', permission: 'KN_ALERTING__INGEST' },
      ...(winsBuilt ? [
        { kind: 'route', key: 'wins', permission: 'KN_ALERTING__WIN' },
        { kind: 'route', key: 'win-publications', permission: 'KN_ALERTING__WIN' },
        { kind: 'route', key: 'target-resolutions', permission: 'KN_ALERTING__RESOLVE_TARGET' },
        { kind: 'route', key: 'recent-wins', permission: null },
        { kind: 'route', key: 'win-stats', permission: null },
      ] : []),
    ]);
    if (winsBuilt) {
      const delegated = isRecord(consent.delegated) ? consent.delegated : {};
      const reads = Array.isArray(delegated.objects) ? delegated.objects.filter(isRecord) : [];
      expect(reads.map((o) => ({ collection: o.collection, actions: o.actions }))).toEqual([
        { collection: 'kn_alerting_targets', actions: ['read'] },
        { collection: 'kn_alerting_watches', actions: ['read'] },
        { collection: 'kn_alerting_alerts', actions: ['read'] },
        { collection: 'kn_alerting_wins', actions: ['read'] },
      ]);
      expect(delegated.userCollections).toBeUndefined();
      for (const key of ['wins', 'win-publications', 'target-resolutions']) {
        const route = capabilities.find((c) => c.key === key);
        expect(route?.actsFor).toBe('caller');
        expect(route?.principal).toBe(true);
      }
    } else {
      expect(consent.delegated).toBeUndefined();
    }
    expect(consent.credentials ?? [], show(plan)).toEqual([]);
  });

  test('the first install needs allowDestructive and then applies', async ({ request }) => {
    need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN: tenant A already has kn-alerting installed');
    const client = tenantB as Client;
    const planned = { operation: 'install' as const, versionId: versionId as string };
    const plan = await planOf(request, client, planned);
    const digest = resourceOf(plan).id;
    expectError(await applyOf(request, client, planned, digest, false), 409, 'DESTRUCTIVE_NOT_ALLOWED');
    const applied = await applyOf(request, client, planned, digest, true);
    expect(applied.status, show(applied)).toBe(201);
    const installed = relatedId(resourceOf(applied), 'tenantModule');
    await uninstallQuietly(request, client, installed, true);
  });

  // -------------------------------------------------------------------------------------------
  // C2: targets
  // -------------------------------------------------------------------------------------------

  test('a second target with the same source and externalId is refused; another source is allowed', async ({ request }) => {
    const first = await newTarget(request);
    const again = await postTarget(request, admin, { source: first.attributes.source, externalId: first.attributes.externalId, name: 'Again' });
    expect(again.status, show(again)).toBe(409);
    expect(errorsOf(again)[0]?.code, show(again)).toBe('UNIQUE_VIOLATION');
    const other = await postTarget(request, admin, { source: 'acc-p601-other', externalId: first.attributes.externalId, name: 'Other' });
    expect(other.status, show(other)).toBe(201);
  });

  test("a target's source and externalId cannot be changed", async ({ request }) => {
    const target = await newTarget(request);
    for (const attribute of ['source', 'externalId']) {
      const changed = await patchRecord(request, admin, TARGETS, target.id, { [attribute]: 'acc-p601-changed' });
      expect(changed.status, show(changed)).toBe(400);
      expect(errorsOf(changed)[0]?.source?.pointer, show(changed)).toBe(`/data/attributes/${attribute}`);
    }
  });

  test('a member reads targets and cannot create, edit or delete one', async ({ request }) => {
    const target = await newTarget(request);
    const read = await call(request, memberA.client, 'GET', `/api/${TARGETS}/${target.id}`);
    expect(read.status, show(read)).toBe(200);
    expectError(await postTarget(request, memberA.client, { source: 'acc-p601', externalId: 'x', name: 'x' }), 403, 'FORBIDDEN');
    expectError(await patchRecord(request, memberA.client, TARGETS, target.id, { name: 'renamed' }), 403, 'FORBIDDEN');
    expectError(await call(request, memberA.client, 'DELETE', `/api/${TARGETS}/${target.id}`), 403, 'FORBIDDEN');
  });

  // -------------------------------------------------------------------------------------------
  // C3, C7: member watches under owner scope
  // -------------------------------------------------------------------------------------------

  test("a member's watch is stamped as theirs, and their list holds only their watches", async ({ request }) => {
    const target = await newTarget(request);
    const mine = await newWatch(request, memberA.client, target.id);
    expect(relatedId(mine, 'member')).toBe(memberA.userId);
    await newWatch(request, memberB.client, target.id);
    const list = await listed(request, memberA.client, WATCHES);
    expect(list.length).toBeGreaterThan(0);
    for (const row of list) expect(relatedId(row, 'member'), JSON.stringify(row)).toBe(memberA.userId);
    expect(list.map((row) => row.id)).toContain(mine.id);
  });

  test("another member's watch answers 404 on get, update and delete, also with If-Match", async ({ request }) => {
    const target = await newTarget(request);
    const theirs = await newWatch(request, memberB.client, target.id);
    const path = `/api/${WATCHES}/${theirs.id}`;
    expectError(await call(request, memberA.client, 'GET', path), 404, 'NOT_FOUND');
    expectError(await patchRecord(request, memberA.client, WATCHES, theirs.id, { status: 'paused' }), 404, 'NOT_FOUND');
    expectError(await call(request, memberA.client, 'DELETE', path), 404, 'NOT_FOUND');
    const own = await call(request, memberB.client, 'GET', path);
    const etag = own.headers.etag ?? '"0"';
    for (const tag of [etag, '"stale"']) {
      expectError(await patchRecord(request, memberA.client, WATCHES, theirs.id, { status: 'paused' }, {}, tag), 404, 'NOT_FOUND');
      expectError(await callWithHeaders(request, memberA.client, 'DELETE', path, undefined, { 'If-Match': tag }), 404, 'NOT_FOUND');
    }
    const still = await call(request, memberB.client, 'GET', path);
    expect(resourceOf(still).attributes.status, show(still)).toBe('active');
  });

  test('a member cannot create a watch for another member or reassign one', async ({ request }) => {
    const target = await newTarget(request);
    expectError(await postWatch(request, memberA.client, { target: target.id, member: memberB.userId }), 400, 'OWNER_MISMATCH');
    const mine = await newWatch(request, memberA.client, target.id);
    expectError(await patchRecord(request, memberA.client, WATCHES, mine.id, {}, { member: toUser(memberB.userId) }), 400, 'OWNER_IMMUTABLE');
    expectError(await patchRecord(request, memberA.client, WATCHES, mine.id, {}, { member: toUser(null) }), 400, 'OWNER_IMMUTABLE');
  });

  test('dateEnd before dateStart is refused by the dates-in-order rule; equal dates pass', async ({ request }) => {
    const target = await newTarget(request);
    const refused = await postWatch(request, memberA.client, { target: target.id, attributes: { dateStart: '2027-03-10', dateEnd: '2027-03-09' } });
    const error = expectError(refused, 422, 'VALIDATION_RULE_FAILED', '/data/attributes/dateEnd');
    expect(error.detail, show(refused)).toBe('The end date is before the start date.');
    const equal = await postWatch(request, memberA.client, { target: target.id, attributes: { dateStart: '2027-03-10', dateEnd: '2027-03-10' } });
    expect(equal.status, show(equal)).toBe(201);
    const open = await postWatch(request, memberA.client, { target: target.id, attributes: { dateEnd: '2027-03-01' } });
    expect(open.status, `one date alone passes: ${show(open)}`).toBe(201);
  });

  test('a quantity or minDuration below 1, or a malformed date, is refused', async ({ request }) => {
    const target = await newTarget(request);
    for (const [attribute, value] of [
      ['quantity', 0],
      ['minDuration', 0],
      ['dateStart', '2027-13-40'],
    ] as const) {
      const refused = await postWatch(request, memberA.client, { target: target.id, attributes: { [attribute]: value } });
      expect(refused.status, show(refused)).toBe(400);
      expect(errorsOf(refused)[0]?.source?.pointer, show(refused)).toBe(`/data/attributes/${attribute}`);
    }
  });

  test('a watch defaults to the email channel and refuses an unknown one', async ({ request }) => {
    const target = await newTarget(request);
    const made = await newWatch(request, memberA.client, target.id);
    expect(made.attributes.channels).toEqual(['email']);
    expect(made.attributes.status).toBe('active');
    const refused = await postWatch(request, memberA.client, { target: target.id, attributes: { channels: ['pigeon'] } });
    expect(refused.status, show(refused)).toBe(400);
    expect(errorsOf(refused)[0]?.source?.pointer, show(refused)).toBe('/data/attributes/channels');
  });

  test('a member pauses and resumes a watch; any other status is refused', async ({ request }) => {
    const target = await newTarget(request);
    const made = await newWatch(request, memberA.client, target.id);
    for (const status of ['paused', 'active']) {
      const patched = await patchRecord(request, memberA.client, WATCHES, made.id, { status });
      expect(patched.status, show(patched)).toBe(200);
      expect(resourceOf(patched).attributes.status).toBe(status);
    }
    for (const status of ['expired', 'ACTIVE', '']) {
      const refused = await patchRecord(request, memberA.client, WATCHES, made.id, { status });
      expect(refused.status, show(refused)).toBe(400);
    }
  });

  test("a watch's target cannot be changed", async ({ request }) => {
    const first = await newTarget(request);
    const second = await newTarget(request);
    const made = await newWatch(request, memberA.client, first.id);
    const refused = await patchRecord(request, memberA.client, WATCHES, made.id, {}, { target: toTarget(second.id) });
    expect(refused.status, show(refused)).toBe(400);
    const read = await call(request, memberA.client, 'GET', `/api/${WATCHES}/${made.id}`);
    expect(relatedId(resourceOf(read), 'target')).toBe(first.id);
  });

  test("staff with VIEW_ALL_DATA list every member's watches and get 404 writing one", async ({ request }) => {
    const target = await newTarget(request);
    const a = await newWatch(request, memberA.client, target.id);
    const b = await newWatch(request, memberB.client, target.id);
    const seen = (await listed(request, staff.client, WATCHES, `filter[target]=${target.id}`)).map((row) => row.id);
    expect(seen).toEqual(expect.arrayContaining([a.id, b.id]));
    const write = await patchRecord(request, staff.client, WATCHES, a.id, { status: 'paused' });
    expect([403, 404], show(write)).toContain(write.status);
    expectError(await call(request, staff.client, 'DELETE', `/api/${WATCHES}/${b.id}`), write.status, write.status === 404 ? 'NOT_FOUND' : 'FORBIDDEN');
  });

  test("an admin with MODIFY_ALL_DATA creates and edits a watch for a member, and it stays the member's", async ({ request }) => {
    const target = await newTarget(request);
    const created = await postWatch(request, admin, { target: target.id, member: memberA.userId });
    expect(created.status, show(created)).toBe(201);
    const watch = resourceOf(created);
    expect(relatedId(watch, 'member')).toBe(memberA.userId);
    const patched = await patchRecord(request, admin, WATCHES, watch.id, { quantity: 3 });
    expect(patched.status, show(patched)).toBe(200);
    expect(relatedId(resourceOf(patched), 'member')).toBe(memberA.userId);
    const seen = await call(request, memberA.client, 'GET', `/api/${WATCHES}/${watch.id}`);
    expect(resourceOf(seen).attributes.quantity, show(seen)).toBe(3);
  });

  // -------------------------------------------------------------------------------------------
  // C8: the watch cap is a member quota
  // -------------------------------------------------------------------------------------------

  test('a member quota on active watches refuses the create over the cap with QUOTA_EXCEEDED', async ({ request }) => {
    const member = await freshMember(request);
    const target = await newTarget(request);
    const cap = await watchCap(request, 2);
    try {
      await newWatch(request, member.client, target.id);
      await newWatch(request, member.client, target.id);
      const over = await postWatch(request, member.client, { target: target.id });
      const error = expectError(over, 409, 'QUOTA_EXCEEDED');
      expect(error.meta?.kind, show(over)).toBe('member');
      expect(error.meta?.limit, show(over)).toBe(2);
      expect(error.meta?.used, show(over)).toBe(2);
      expect(error.meta?.owner, show(over)).toBe(member.userId);
    } finally {
      await dropRow(request, admin, 'member-quotas', cap);
    }
  });

  test('a paused watch does not count, and resuming over the cap is refused', async ({ request }) => {
    const member = await freshMember(request);
    const target = await newTarget(request);
    const cap = await watchCap(request, 1);
    try {
      const first = await newWatch(request, member.client, target.id);
      const paused = await patchRecord(request, member.client, WATCHES, first.id, { status: 'paused' });
      expect(paused.status, show(paused)).toBe(200);
      await newWatch(request, member.client, target.id);
      expectError(await patchRecord(request, member.client, WATCHES, first.id, { status: 'active' }), 409, 'QUOTA_EXCEEDED');
    } finally {
      await dropRow(request, admin, 'member-quotas', cap);
    }
  });

  test('a watch an admin creates for a member counts against that member', async ({ request }) => {
    const member = await freshMember(request);
    const target = await newTarget(request);
    const cap = await watchCap(request, 1, ['PORTAL', 'INTERNAL']);
    try {
      const created = await postWatch(request, admin, { target: target.id, member: member.userId });
      expect(created.status, show(created)).toBe(201);
      const over = await postWatch(request, member.client, { target: target.id });
      const error = expectError(over, 409, 'QUOTA_EXCEEDED');
      expect(error.meta?.owner, show(over)).toBe(member.userId);
      const another = await postWatch(request, admin, { target: target.id, member: member.userId });
      expectError(another, 409, 'QUOTA_EXCEEDED');
    } finally {
      await dropRow(request, admin, 'member-quotas', cap);
    }
  });

  // -------------------------------------------------------------------------------------------
  // C4–C6: what only the module writes
  // -------------------------------------------------------------------------------------------

  test('no caller but the module writes slots, alerts or deliveries, MODIFY_ALL_DATA included', async ({ request }) => {
    const target = await newTarget(request);
    const watch = await newWatch(request, memberA.client, target.id);
    const attempts: [string, Record<string, unknown>, Record<string, unknown>][] = [
      [SLOTS, { slotKey: 'k', status: 'available', lastSeenAt: '2027-01-01T00:00:00Z', lastChangeAt: '2027-01-01T00:00:00Z' }, { target: toTarget(target.id) }],
      [ALERTS, { slotKey: 'k', episode: 'e' }, { watch: { data: { type: WATCHES, id: watch.id } } }],
      [DELIVERIES, { channel: 'email', status: 'pending' }, {}],
    ];
    for (const caller of [admin, memberA.client, staff.client]) {
      for (const [collection, attributes, relationships] of attempts) {
        const tried = await call(request, caller, 'POST', `/api/${collection}`, { data: { type: collection, attributes, relationships } });
        expect(tried.status, `${caller.label} on ${collection}: ${show(tried)}`).toBe(403);
      }
    }
  });

  test('a member reads no slot', async ({ request }) => {
    expectError(await call(request, memberA.client, 'GET', `/api/${SLOTS}`), 403, 'FORBIDDEN');
  });

  test('deleting a target needs MODIFY_ALL_DATA over its watches; then its watches go with it', async ({ request }) => {
    const target = await newTarget(request);
    const a = await newWatch(request, memberA.client, target.id);
    const deleted = await call(request, admin, 'DELETE', `/api/${TARGETS}/${target.id}`);
    expect(deleted.status, show(deleted)).toBe(204);
    expectError(await call(request, memberA.client, 'GET', `/api/${WATCHES}/${a.id}`), 404, 'NOT_FOUND');
    // An operator profile with ALL on targets and read on watches, without MODIFY_ALL_DATA, cannot
    // cascade into another user's watch.
    const operatorProfile = await profileWith(request, { [TARGETS]: { canCreate: true, canRead: true, canEdit: true, canDelete: true }, [WATCHES]: READ });
    const operator = await userOn(request, operatorProfile, 'INTERNAL', 'operator');
    users.push(operator.userId);
    await admitted(request, operator.client, `/api/${TARGETS}?page[size]=1`);
    const other = await newTarget(request);
    const kept = await newWatch(request, memberA.client, other.id);
    const refused = await call(request, operator.client, 'DELETE', `/api/${TARGETS}/${other.id}`);
    expect(refused.status, show(refused)).toBeGreaterThanOrEqual(400);
    const still = await call(request, memberA.client, 'GET', `/api/${WATCHES}/${kept.id}`);
    expect(still.status, show(still)).toBe(200);
  });

  test("a second tenant with kn-alerting installed sees none of the first tenant's targets or watches", async ({ request }) => {
    const client = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const target = await newTarget(request);
    await newWatch(request, memberA.client, target.id);
    const other = await install(request, client, versionId as string);
    try {
      const targets = await listed(request, client, TARGETS);
      expect(targets.map((row) => row.id)).not.toContain(target.id);
      const watches = await listed(request, client, WATCHES);
      expect(watches).toEqual([]);
      expectError(await call(request, client, 'GET', `/api/${TARGETS}/${target.id}`), 404, 'NOT_FOUND');
    } finally {
      await uninstallQuietly(request, client, other, true);
    }
  });

  // -------------------------------------------------------------------------------------------
  // C9: packaged validation rules
  // -------------------------------------------------------------------------------------------

  /** A test package's collection with two dates and its rule on `ruleOn`. */
  function rulePackage(collection: string, idPrefix: string, ruleOn: string) {
    const field = (name: string) => ({ collectionId: collection, name, fieldType: 'DATE', displayName: name });
    return [
      recordsFile('collections', [{ name: collection, displayName: 'Acceptance rule items', idPrefix }]),
      recordsFile('fields', [field('dateStart'), field('dateEnd')]),
      recordsFile('validation-rules', [
        {
          collectionId: ruleOn,
          name: DATES_RULE,
          errorConditionFormula: 'AND(NOT(ISBLANK(dateStart)), NOT(ISBLANK(dateEnd)), dateEnd < dateStart)',
          errorMessage: 'The end date is before the start date.',
          errorField: 'dateEnd',
        },
      ]),
    ];
  }

  test('a package rule on a collection the package does not create is refused at plan', async ({ request, moduleFixture }) => {
    const id = fixtureModuleId();
    const collection = `${id.replace(/-/g, '_')}_items`;
    const prefixes = await packagePrefixes(request, admin, call, [collection]);
    const idPrefix = packagePrefix(prefixes, collection);
    const space = moduleFixture.space('p601-foreign-rule');
    const url = serveTestPackage(space, id, '1.0.0', rulePackage(collection, idPrefix, WATCHES), { system: [], objects: [] });
    const stored = await registerVersion(request, admin, url, VERSIONS);
    try {
      const plan = await planOf(request, admin, { operation: 'install', versionId: stored });
      const blocker = blockersOf(plan).find((finding) => finding.code === 'MODULE_COLLECTION_NOT_OWN');
      expect(blocker, show(plan)).toBeDefined();
      expect(blocker?.meta?.type, show(plan)).toBe('validation-rules');
      expect(blocker?.meta?.collection, show(plan)).toBe(WATCHES);
    } finally {
      await call(request, admin, 'DELETE', `${VERSIONS}/${stored}`);
    }
  });

  test('uninstall removes the unedited dates-in-order rule; a deactivated one survives an upgrade', async ({ request, moduleFixture }) => {
    const id = fixtureModuleId();
    const collection = `${id.replace(/-/g, '_')}_items`;
    const prefixes = await packagePrefixes(request, admin, call, [collection]);
    const idPrefix = packagePrefix(prefixes, collection);
    const space = moduleFixture.space('p601-own-rule');
    const rulesOf = async (): Promise<Resource[]> =>
      (await listed(request, admin, 'validation-rules', `filter[name]=${DATES_RULE}`)).filter(
        (row) => JSON.stringify(row).includes(collection) || relatedId(row, 'collectionId') !== null,
      );
    const ruleRow = async (): Promise<Resource | undefined> => {
      const collectionRows = await listed(request, admin, 'collections', `filter[name]=${collection}`);
      if (collectionRows.length === 0) return undefined;
      return (await rulesOf()).find((row) => relatedId(row, 'collectionId') === collectionRows[0].id);
    };
    const first = await registerVersion(request, admin, serveTestPackage(space, id, '1.0.0', rulePackage(collection, idPrefix, collection), { system: [], objects: [] }), VERSIONS);
    const second = await registerVersion(request, admin, serveTestPackage(space, id, '1.0.1', rulePackage(collection, idPrefix, collection), { system: [], objects: [] }), VERSIONS);
    let installed: string | null = null;
    try {
      // Installed and unedited: the uninstall removes it with the package.
      installed = await install(request, admin, first);
      expect(await ruleRow(), 'the packaged rule is written').toBeDefined();
      await uninstallQuietly(request, admin, installed, true);
      installed = null;
      expect(await ruleRow(), 'the uninstall removed the rule').toBeUndefined();

      // Installed again, deactivated by the tenant, then upgraded: the edit survives.
      installed = await install(request, admin, first);
      const rule = await ruleRow();
      expect(rule).toBeDefined();
      const off = await patchRecord(request, admin, 'validation-rules', (rule as Resource).id, { active: false });
      expect(off.status, show(off)).toBe(200);
      await planAndApply(request, admin, { operation: 'upgrade', installId: installed, versionId: second });
      await awaitActive(request, admin, installed);
      const after = await ruleRow();
      expect(after?.attributes.active, JSON.stringify(after)).toBe(false);
    } finally {
      await uninstallQuietly(request, admin, installed, true);
      await call(request, admin, 'DELETE', `${VERSIONS}/${second}`);
      await call(request, admin, 'DELETE', `${VERSIONS}/${first}`);
    }
  });

  // -------------------------------------------------------------------------------------------
  // C10: the pages
  // -------------------------------------------------------------------------------------------

  /** Gives the portal user's own profile the member grants for one case; returns the cleanup. */
  async function grantPortalMember(request: APIRequestContext): Promise<() => Promise<void>> {
    const user = await portalUser(request);
    const profile = relatedId(user, 'profileId') ?? String(user.attributes.profileId ?? '');
    // A case that timed out could not run its cleanup (its request context was closed): drop the
    // page grants it left on the shared profile, so a retry can grant them again.
    for (const collection of Object.keys(PAGE_GRANTS)) {
      const id = await collectionId(request, collection);
      for (const left of await listed(request, admin, 'profile-object-permissions', `filter[profileId][eq]=${profile}&filter[collectionId][eq]=${id}`)) {
        await dropRow(request, admin, 'profile-object-permissions', left.id);
      }
    }
    const made = await grantOn(request, profile, { ...MEMBER_GRANTS, ...PAGE_GRANTS });
    return async () => {
      for (const grant of made.objects) await dropRow(request, admin, 'profile-object-permissions', grant);
    };
  }

  test('(browser) a portal member lists their watches, creates one from a target and pauses it', async ({ page, request }) => {
    test.skip(!browserConfigured() || !portalConfigured(), 'needs UI_BASE_URL, UI_TENANT_SLUG, UI_PORTAL_USER_ID (a portal user) and MAILPIT_URL');
    const target = await newTarget(request, { name: `Watchable ${Date.now().toString(36)}` });
    const ungrant = await grantPortalMember(request);
    let unoffer: () => Promise<void> = async () => undefined;
    try {
      unoffer = await signInPortal(page, request);
      // The list holds every target of the run, so the new one may sit past its first page: the
      // member opens the list, then the target's own page.
      await page.goto(uiPath('/m/kn-alerting/targets'));
      await expect(page.getByRole('heading').first()).toBeVisible();
      await page.goto(uiPath(`/m/kn-alerting/targets/${target.id}`));
      await expect(page.getByText(String(target.attributes.name)).first()).toBeVisible();
      // Spec p6/01 C10: the target's detail links to the new-watch form (kn-alerting labels it
      // "Watch this"); the form takes the target from its reference picker. The package names no
      // display field (§ Notes, C2–C6), so the picker finds a target by its id and labels each
      // option with the collection's name: the id's search has one option.
      await page
        .getByRole('link', { name: /new watch|watch this/i })
        .or(page.getByRole('button', { name: /new watch|watch this/i }))
        .first()
        .click();
      await expect(page).toHaveURL(/\/m\/kn-alerting\/watches\/new/);
      const picker = page.getByTestId('field-target');
      await picker.fill(target.id);
      const listbox = await picker.getAttribute('aria-controls');
      await page.locator(`[id="${listbox}"]`).getByRole('option').first().click();
      await page.getByRole('button', { name: /save|create/i }).first().click();
      await expect(page).toHaveURL(/\/m\/kn-alerting\/watches\/[0-9a-f-]{36}/);
      // The list shows the target as a reference with no display field, so the row is found by
      // the new watch's link.
      const watchId = new URL(page.url()).pathname.split('/').pop() ?? '';
      await page.goto(uiPath('/m/kn-alerting/watches'));
      const row = page.locator(`a[href$="/m/kn-alerting/watches/${watchId}"]`).first();
      await expect(row).toBeVisible();
      await row.click();
      // The detail's own Edit (each field also has an inline "Edit <field>" button).
      await page.getByTestId('edit-button').click();
      await page.getByTestId('field-status').selectOption('paused');
      await page.getByTestId('save-button').click();
      await expect(page.getByTestId('inline-field-status')).toContainText(/paused/i);
    } finally {
      await unoffer();
      await ungrant();
    }
  });

  test('(browser) a portal member sees only portal pages; the setup page needs VIEW_SETUP', async ({ page, request }) => {
    test.skip(!browserConfigured() || !portalConfigured(), 'needs UI_BASE_URL, UI_TENANT_SLUG, UI_PORTAL_USER_ID (a portal user) and MAILPIT_URL');
    const ungrant = await grantPortalMember(request);
    let unoffer: () => Promise<void> = async () => undefined;
    try {
      unoffer = await signInPortal(page, request);
      await page.goto(uiPath('/m/kn-alerting/watches'));
      await expect(page.getByRole('heading').first()).toBeVisible();
      await page.goto(uiPath('/m/kn-alerting/setup'));
      await expect(page.getByText(/Alerting/).and(page.getByRole('heading'))).toHaveCount(0);
    } finally {
      await unoffer();
      await ungrant();
    }
  });

  test('(browser) the setup page shows targets, watches and the watch caps of the collection', async ({ page, request }) => {
    test.skip(!browserConfigured(), 'needs UI_BASE_URL, UI_TENANT_SLUG, UI_USERNAME and UI_PASSWORD');
    const target = await newTarget(request, { name: `Setup ${Date.now().toString(36)}` });
    const cap = await watchCap(request, 5);
    try {
      await signIn(page);
      await page.goto(uiPath('/m/kn-alerting/setup'));
      await expect(page.getByText(String(target.attributes.name)).first()).toBeVisible();
      for (const tab of ['Watches', 'Watch caps']) {
        await page.getByRole('tab', { name: tab }).click();
        await expect(page.getByRole('tabpanel')).toBeVisible();
      }
      // The Watch caps tab lists the member quotas of kn_alerting_watches (its view filters by the
      // collection and shows no collection column): the cap is one of its rows.
      const read = await call(request, admin, 'GET', `/api/member-quotas/${cap}`);
      expect(read.status, show(read)).toBe(200);
      const capName = String(resourceOf(read).attributes.name);
      await expect(page.getByRole('tabpanel').getByText(capName, { exact: true }).first()).toBeVisible();
    } finally {
      await dropRow(request, admin, 'member-quotas', cap);
    }
  });
});
