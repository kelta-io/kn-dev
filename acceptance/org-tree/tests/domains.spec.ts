/**
 * P9.10 — custom domains through the API: add, validate, check, move, remove, the one-holder rule
 * and the quotas (spec: kn-dev/specs/p9/10-custom-domains.md → Domains, The proof: R1–R12, R35,
 * C2, C4, C16). Kelta Next suite, black-box, through tenant A's admin API.
 * Environment: support/org-tree.ts and support/domains.ts. DNS_STAND_IN_URL opens the cases that
 * publish a proof; MEMBER_TOKEN, tenant B and PLATFORM_TOKEN with ALLOW_MUTATION=1 open one or two
 * cases each.
 */
import { test, expect } from '@playwright/test';

import {
  admin,
  adminSetting,
  ALLOW_MUTATION,
  call,
  checkHeadroom,
  cleanUp,
  createNode,
  createShapeTypes,
  deleteNode,
  expectError,
  expectStatus,
  member,
  ownRootNodeId,
  ownTenantId,
  platform,
  resourceOf,
  resourcesOf,
  restoreTenantValue,
  RUN,
  setTenantValue,
  SETTLE_MS,
  shapeTypeNames,
  shapeTypes,
  tenantB,
  tenantValue,
} from '../support/org-tree';
import {
  activate,
  addDomain,
  checkDomainHeadroom,
  checksOf,
  checkUntil,
  clearProofs,
  clearTxt,
  DNS_WAIT,
  dnsStandIn,
  DOMAINS,
  domainRow,
  dropDomains,
  eventually,
  getDomain,
  patchDomain,
  postCheck,
  postDomain,
  proofOf,
  publishTxt,
  testHost,
} from '../support/domains';
import { relatedId as relatedIdOf } from '../support/sign-in';
import { forSlice } from '../support/slices';
import { wire } from '../../support/wire';

const MAX_DOMAINS = 'quota.max-custom-domains';

test.describe('P9.10 custom domains', forSlice('p9/10'), () => {
  test.beforeAll(async ({ request }) => {
    await checkHeadroom(request);
    await checkDomainHeadroom(request);
  });

  test('an add is pending and names its proof', async ({ request }) => {
    // R3, R9: 201, PENDING, a TXT proof at <label>.<host> with a 43-character token
    const root = await ownRootNodeId(request, admin);
    const owned: string[] = [];
    try {
      const host = testHost('d1');
      const row = await addDomain(request, host, root, owned);
      expect(row.type).toBe(DOMAINS);
      expect(row.attributes.host).toBe(host);
      expect(row.attributes.status).toBe('PENDING');
      expect(relatedIdOf(row, 'orgNode'), 'a tenant-level domain is the root\'s').toBe(root);
      const proof = proofOf(row);
      expect(proof.recordType).toBe('TXT');
      expect(proof.recordName.endsWith(`.${host}`), proof.recordName).toBe(true);
      expect(proof.recordName.startsWith('_'), 'the label is an underscore name').toBe(true);
      expect(proof.recordValue).toMatch(/^kn-domain-verification=[A-Za-z0-9_-]{43}$/);
      const other = await addDomain(request, testHost('d1b'), root, owned);
      expect(proofOf(other).recordValue, 'every row has its own token').not.toBe(proof.recordValue);
      expect(Object.keys(row.attributes)).toContain('routing');
    } finally {
      await dropDomains(request, owned);
    }
  });

  test('a host that is not an ASCII host name is refused', async ({ request }) => {
    // R1: one label, a trailing dot, a wildcard, a port, a scheme, a path, IP literals, a long label,
    // non-ASCII, a broken A-label, a reserved hyphen label; an empty host is `required`
    const root = await ownRootNodeId(request, admin);
    const owned: string[] = [];
    try {
      const bad = [
        'localhost',
        `trailing-${RUN}.example.test.`,
        `*.wild-${RUN}.example.test`,
        `port-${RUN}.example.test:443`,
        `https://scheme-${RUN}.example.test`,
        `path-${RUN}.example.test/app`,
        '192.0.2.10',
        '[2001:db8::1]',
        `${'a'.repeat(64)}.example.test`,
        `-dash-${RUN}.example.test`,
        `under_score-${RUN}.example.test`,
        `bücher-${RUN}.example.test`,
        // `xn--a` decodes to U+0080, a control character IDNA 2008 disallows: invalid in every run
        `xn--a.bad-${RUN}.example.test`,
        `ab--cd.hyphen-${RUN}.example.test`,
        `space ${RUN}.example.test`,
      ];
      for (const host of bad) {
        const result = await postDomain(request, admin, host, root);
        if (result.status === 201) {
          owned.push(resourceOf(result).id);
        }
        expectError(result, 400, 'invalidHost', '/data/attributes/host');
      }
      const empty = await postDomain(request, admin, '', root);
      if (empty.status === 201) {
        owned.push(resourceOf(empty).id);
      }
      expectError(empty, 400, 'required', '/data/attributes/host');
    } finally {
      await dropDomains(request, owned);
    }
  });

  test('upper case is folded', async ({ request }) => {
    // R1, C16: the stored host is lower case; the same host in another case is the same row
    const root = await ownRootNodeId(request, admin);
    const owned: string[] = [];
    try {
      const host = testHost('d2');
      const row = await addDomain(request, host.toUpperCase(), root, owned);
      expect(row.attributes.host).toBe(host);
      const again = await postDomain(request, admin, host, root);
      expectError(again, 409, 'CONFLICT');
    } finally {
      await dropDomains(request, owned);
    }
  });

  test("a public suffix and the platform's own hosts are reserved", async ({ request }) => {
    // R2: a public suffix itself; the API's own host and a host under it, when it has two labels or more
    const root = await ownRootNodeId(request, admin);
    const owned: string[] = [];
    try {
      for (const host of ['co.uk', 'github.io']) {
        const result = await postDomain(request, admin, host, root);
        if (result.status === 201) {
          owned.push(resourceOf(result).id);
        }
        expectError(result, 400, 'reservedHost', '/data/attributes/host');
      }
      const ownHost = new URL(admin.base).hostname;
      if (ownHost.includes('.') && !/^[0-9.]+$/.test(ownHost)) {
        for (const host of [ownHost, `under-${RUN}.${ownHost}`]) {
          const result = await postDomain(request, admin, host, root);
          if (result.status === 201) {
            owned.push(resourceOf(result).id);
          }
          expectError(result, 400, 'reservedHost', '/data/attributes/host');
        }
      }
    } finally {
      await dropDomains(request, owned);
    }
  });

  test('one row per host per tenant', async ({ request }) => {
    // R3: a second add of the host answers 409 CONFLICT naming the first; orgNode is required and checked
    const root = await ownRootNodeId(request, admin);
    const owned: string[] = [];
    try {
      const host = testHost('d3');
      const first = await addDomain(request, host, root, owned);
      const second = await postDomain(request, admin, host, root);
      const conflict = expectError(second, 409, 'CONFLICT');
      expect(conflict.meta?.id, "meta.id names the tenant's row").toBe(first.id);
      expectError(await postDomain(request, admin, testHost('d3b'), null), 400, 'required', '/data/relationships/orgNode');
      expectError(
        await postDomain(request, admin, testHost('d3c'), wire('org', '00000000-0000-7000-8000-000000000000')),
        400,
        'reference',
        '/data/relationships/orgNode',
      );
    } finally {
      await dropDomains(request, owned);
    }
  });

  test('two tenants may add the same host', async ({ request }) => {
    // R3, C2, R35: no conflict across tenants at add time, and neither tenant sees the other's row
    test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const other = tenantB as NonNullable<typeof tenantB>;
    const rootA = await ownRootNodeId(request, admin);
    const rootB = await ownRootNodeId(request, other);
    const ownedA: string[] = [];
    const ownedB: string[] = [];
    try {
      const host = testHost('d4');
      const a = await addDomain(request, host, rootA, ownedA);
      const b = await addDomain(request, host, rootB, ownedB, other);
      expect(proofOf(b).recordValue, 'each tenant gets its own token').not.toBe(proofOf(a).recordValue);
      const listed = await call(request, admin, 'GET', `/api/${DOMAINS}?filter[host][eq]=${encodeURIComponent(host)}`);
      expectStatus(listed, 200);
      expect(resourcesOf(listed).map((row) => row.id)).toEqual([a.id]);
    } finally {
      await dropDomains(request, ownedA);
      await dropDomains(request, ownedB, other);
    }
  });

  test("another tenant's domain is not found", async ({ request }) => {
    // R35, R11: by id, another tenant's row is 404 for a read, a change and a delete; a check naming it is 400 reference
    test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const other = tenantB as NonNullable<typeof tenantB>;
    const rootB = await ownRootNodeId(request, other);
    const ownedB: string[] = [];
    try {
      const row = await addDomain(request, testHost('d5'), rootB, ownedB, other);
      expectStatus(await getDomain(request, admin, row.id), 404);
      expectStatus(await call(request, admin, 'PATCH', `/api/${DOMAINS}/${row.id}`, { data: { type: DOMAINS, id: row.id, attributes: {} } }), 404);
      expectError(await postCheck(request, admin, row.id), 400, 'reference', '/data/relationships/domain');
      expectStatus(await call(request, admin, 'DELETE', `/api/${DOMAINS}/${row.id}`), 404);
      expect((await domainRow(request, row.id, other)).attributes.status, 'untouched').toBe('PENDING');
    } finally {
      await dropDomains(request, ownedB, other);
    }
  });

  test('a domain moves to another node and keeps its host', async ({ request }) => {
    // R5: orgNode changes; host is immutable; server-written attributes are read-only
    const types = shapeTypes('d6');
    await createShapeTypes(request, admin, types);
    const root = await ownRootNodeId(request, admin);
    const reseller = await createNode(request, admin, `reseller d6 ${RUN}`, types.reseller, root);
    const owned: string[] = [];
    try {
      const row = await addDomain(request, testHost('d6'), root, owned);
      const moved = await patchDomain(request, row.id, {}, reseller);
      expectStatus(moved, 200);
      expect(relatedIdOf(resourceOf(moved), 'orgNode')).toBe(reseller);
      expectError(await patchDomain(request, row.id, { host: testHost('d6b') }), 400, 'immutable', '/data/attributes/host');
      expectError(await patchDomain(request, row.id, { status: 'ACTIVE' }), 400, 'readOnly', '/data/attributes/status');
      expect((await domainRow(request, row.id)).attributes.status).toBe('PENDING');
    } finally {
      await dropDomains(request, owned);
      await cleanUp(request, admin, [reseller], shapeTypeNames(types));
    }
  });

  test('a node with a domain is not deleted', async ({ request }) => {
    // R7: 409 IN_USE naming the domain; the delete goes through once the domain is gone
    const types = shapeTypes('d7');
    await createShapeTypes(request, admin, types);
    const root = await ownRootNodeId(request, admin);
    const reseller = await createNode(request, admin, `reseller d7 ${RUN}`, types.reseller, root);
    const owned: string[] = [];
    try {
      const row = await addDomain(request, testHost('d7'), reseller, owned);
      const refused = expectError(await deleteNode(request, admin, reseller), 409, 'IN_USE');
      expect(JSON.stringify(refused.meta?.dependants)).toContain(row.id);
      await dropDomains(request, owned);
      expectStatus(await deleteNode(request, admin, reseller), 204);
    } finally {
      await dropDomains(request, owned);
      await cleanUp(request, admin, [reseller], shapeTypeNames(types));
    }
  });

  test('a removed domain is gone', async ({ request }) => {
    // R6: 204, then 404; its checks go with it (the check needs a resolver that answers NXDOMAIN)
    test.skip(dnsStandIn === null, DNS_WAIT);
    const root = await ownRootNodeId(request, admin);
    const owned: string[] = [];
    try {
      const row = await addDomain(request, testHost('d8'), root, owned);
      await checkUntil(request, admin, row.id, 'RECORD_MISSING');
      expect((await checksOf(request, row.id)).length, 'the check is listed').toBeGreaterThan(0);
      expectStatus(await call(request, admin, 'DELETE', `/api/${DOMAINS}/${row.id}`), 204);
      expectStatus(await getDomain(request, admin, row.id), 404);
      expect(await checksOf(request, row.id), 'its checks went with it').toEqual([]);
    } finally {
      await dropDomains(request, owned);
    }
  });

  test('a member neither adds nor reads domains', async ({ request }) => {
    // R4: MANAGE_DOMAINS writes; MANAGE_DOMAINS or VIEW_SETUP reads (Standard User holds neither)
    test.skip(member === null, 'needs MEMBER_TOKEN');
    const caller = member as NonNullable<typeof member>;
    const root = await ownRootNodeId(request, admin);
    const owned: string[] = [];
    try {
      const refused = await postDomain(request, caller, testHost('d9'), root);
      if (refused.status === 201) {
        owned.push(resourceOf(refused).id);
      }
      expectError(refused, 403, 'FORBIDDEN');
      const row = await addDomain(request, testHost('d9b'), root, owned);
      expect([403, 404]).toContain((await getDomain(request, caller, row.id)).status);
      expect([403, 404]).toContain((await postCheck(request, caller, row.id)).status);
      expect([403, 404]).toContain((await call(request, caller, 'DELETE', `/api/${DOMAINS}/${row.id}`)).status);
    } finally {
      await dropDomains(request, owned);
    }
  });

  test('a check without the record finds it missing', async ({ request }) => {
    // R10, R11: RECORD_MISSING, the row stays PENDING, the check is kept and listed
    test.skip(dnsStandIn === null, DNS_WAIT);
    const root = await ownRootNodeId(request, admin);
    const owned: string[] = [];
    const proofs: string[] = [];
    try {
      const row = await addDomain(request, testHost('d10'), root, owned);
      const proof = proofOf(row);
      proofs.push(proof.recordName);
      await clearTxt(proof.recordName);
      await publishTxt(proof.recordName, 'kn-domain-verification=not-this-rows-token');
      const check = await postCheck(request, admin, row.id);
      expectStatus(check, 201);
      expect(resourceOf(check).attributes.result).toBe('RECORD_MISSING');
      expect((await domainRow(request, row.id)).attributes.status).toBe('PENDING');
      expect((await checksOf(request, row.id)).map((c) => c.id)).toContain(resourceOf(check).id);
    } finally {
      await dropDomains(request, owned);
      await clearProofs(proofs);
    }
  });

  test('a check with the record activates the host', async ({ request }) => {
    // R10, R11, R12: the proof beside other TXT values → VERIFIED, ACTIVE; the check is listed
    test.skip(dnsStandIn === null, DNS_WAIT);
    const root = await ownRootNodeId(request, admin);
    const owned: string[] = [];
    const proofs: string[] = [];
    try {
      const row = await addDomain(request, testHost('d11'), root, owned);
      const proof = proofOf(row);
      proofs.push(proof.recordName);
      await publishTxt(proof.recordName, 'v=spf1 -all');
      await publishTxt(proof.recordName, proof.recordValue);
      const check = await checkUntil(request, admin, row.id, 'VERIFIED');
      const now = await domainRow(request, row.id);
      expect(now.attributes.status).toBe('ACTIVE');
      expect(now.attributes.lastCheckResult).toBe('VERIFIED');
      expect((await checksOf(request, row.id)).map((c) => c.id)).toContain(check.id);
    } finally {
      await dropDomains(request, owned);
      await clearProofs(proofs);
    }
  });

  test('checks are throttled per domain', async ({ request }) => {
    // R11: a second check inside domains.check.min-interval-seconds answers 429 with Retry-After
    const root = await ownRootNodeId(request, admin);
    const owned: string[] = [];
    try {
      const row = await addDomain(request, testHost('d12'), root, owned);
      const first = await postCheck(request, admin, row.id);
      expectStatus(first, 201);
      expectError(await postCheck(request, admin, row.id), 429, 'RATE_LIMIT_EXCEEDED');
      const other = await addDomain(request, testHost('d12b'), root, owned);
      expectStatus(await postCheck(request, admin, other.id), 201);
    } finally {
      await dropDomains(request, owned);
    }
  });

  test('a published holder keeps the host', async ({ request }) => {
    // R12, R35: both proofs published → tenant B's check is IN_USE, names nobody, and A stays ACTIVE
    test.skip(dnsStandIn === null || tenantB === null, `${DNS_WAIT}; and tenant B`);
    const other = tenantB as NonNullable<typeof tenantB>;
    const rootA = await ownRootNodeId(request, admin);
    const rootB = await ownRootNodeId(request, other);
    const ownedA: string[] = [];
    const ownedB: string[] = [];
    const proofs: string[] = [];
    try {
      const host = testHost('d13');
      const a = await activate(request, host, rootA, ownedA, proofs);
      const b = await addDomain(request, host, rootB, ownedB, other);
      await publishTxt(proofOf(b).recordName, proofOf(b).recordValue);
      const check = await postCheck(request, other, b.id);
      expectStatus(check, 201);
      expect(resourceOf(check).attributes.result).toBe('IN_USE');
      expect(JSON.stringify(check.body), 'IN_USE never names the holder').not.toContain(a.id);
      expect(JSON.stringify(check.body)).not.toContain(rootA);
      expect((await domainRow(request, b.id, other)).attributes.status).toBe('PENDING');
      expect((await domainRow(request, a.id)).attributes.status).toBe('ACTIVE');
    } finally {
      await dropDomains(request, ownedA);
      await dropDomains(request, ownedB, other);
      await clearProofs(proofs);
    }
  });

  test('the DNS owner moves the host to another tenant', async ({ request }) => {
    // R12, C4: A's proof removed and B's published → TAKEOVER_PENDING, then, after
    // domains.takeover.confirm-seconds (a few seconds on the domains overlay), B ACTIVE and A LAPSED (taken-over)
    test.skip(dnsStandIn === null || tenantB === null, `${DNS_WAIT}; and tenant B`);
    const other = tenantB as NonNullable<typeof tenantB>;
    const rootA = await ownRootNodeId(request, admin);
    const rootB = await ownRootNodeId(request, other);
    const ownedA: string[] = [];
    const ownedB: string[] = [];
    const proofs: string[] = [];
    try {
      const host = testHost('d14');
      const a = await activate(request, host, rootA, ownedA, proofs);
      const b = await addDomain(request, host, rootB, ownedB, other);
      await clearTxt(proofOf(a).recordName);
      await publishTxt(proofOf(b).recordName, proofOf(b).recordValue);
      const first = await postCheck(request, other, b.id);
      expectStatus(first, 201);
      expect(resourceOf(first).attributes.result, 'one check never moves a host').toBe('TAKEOVER_PENDING');
      expect(JSON.stringify(first.body), 'TAKEOVER_PENDING never names the holder').not.toContain(a.id);
      expect((await domainRow(request, a.id)).attributes.status, 'A holds until confirmed').toBe('ACTIVE');
      await checkUntil(request, other, b.id, 'VERIFIED');
      expect((await domainRow(request, b.id, other)).attributes.status).toBe('ACTIVE');
      const lapsed = await eventually(
        () => domainRow(request, a.id),
        (row) => row.attributes.status === 'LAPSED',
        SETTLE_MS,
      );
      expect(lapsed.attributes.status).toBe('LAPSED');
      expect(lapsed.attributes.lapsedReason).toBe('taken-over');
    } finally {
      await dropDomains(request, ownedA);
      await dropDomains(request, ownedB, other);
      await clearProofs(proofs);
    }
  });

  test('quota.max-custom-domains refuses an add at the limit', async ({ request }) => {
    // R8: at the limit, 409 QUOTA_EXCEEDED with meta.quota, and nothing is written
    test.skip(platform === null || !ALLOW_MUTATION, 'needs PLATFORM_TOKEN and ALLOW_MUTATION=1');
    const operator = platform as NonNullable<typeof platform>;
    const tenantId = await ownTenantId(request, admin);
    const root = await ownRootNodeId(request, admin);
    const saved = await tenantValue(request, operator, tenantId, MAX_DOMAINS);
    const owned: string[] = [];
    try {
      const used = (((await adminSetting(request, admin, MAX_DOMAINS)).meta.usage as { used?: number } | undefined)?.used) ?? 0;
      await setTenantValue(request, operator, tenantId, MAX_DOMAINS, used + 1);
      await addDomain(request, testHost('d15'), root, owned);
      const refused = await postDomain(request, admin, testHost('d15b'), root);
      if (refused.status === 201) {
        owned.push(resourceOf(refused).id);
      }
      const error = expectError(refused, 409, 'QUOTA_EXCEEDED');
      expect(error.meta?.quota).toBe(MAX_DOMAINS);
    } finally {
      await dropDomains(request, owned);
      await restoreTenantValue(request, operator, tenantId, MAX_DOMAINS, saved);
    }
  });
});
