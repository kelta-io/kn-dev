/**
 * P9.09 — verified email domains through the API: add, validate, check, move, remove, isolation,
 * and the method a domain discovers (spec: kn-dev/specs/p9/09-customer-identity.md → Email
 * domains, The proof: R1–R11, R23, R31, C1). Kelta Next suite, black-box, through tenant A's admin
 * API. Environment: support/org-tree.ts and support/node-identity.ts. DNS_STAND_IN_URL opens the
 * cases that publish a proof; MEMBER_TOKEN and tenant B open one or two cases each.
 */
import { expect, test } from '@playwright/test';

import {
  admin,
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
  resourceOf,
  RUN,
  shapeTypeNames,
  shapeTypes,
  tenantB,
} from '../support/org-tree';
import { addDomain, checkDomainHeadroom, clearProofs, clearTxt, DNS_WAIT, dropDomains, publishTxt, proofOf } from '../support/domains';
import {
  addEmailDomain,
  checkEmailDomainHeadroom,
  checkEmailUntil,
  checkHostUntil,
  dnsStandIn,
  dropEmailDomains,
  EMAIL_DOMAINS,
  emailChecksOf,
  emailDomainRow,
  getEmailDomain,
  passwordMethodName,
  patchEmailDomain,
  postEmailCheck,
  postEmailDomain,
  testDomain,
  verifyEmailDomain,
} from '../support/node-identity';
import { relatedId as relatedIdOf } from '../support/sign-in';
import { forSlice } from '../support/slices';

test.describe('P9.09 verified email domains', forSlice('p9/09'), () => {
  test.beforeAll(async ({ request }) => {
    await checkHeadroom(request);
    await checkEmailDomainHeadroom(request);
  });

  test('an add is pending and names its proof', async ({ request }) => {
    // R1, R3, R9: 201, PENDING, the node, a TXT proof at <label>.<domain> with a 43-character token
    const root = await ownRootNodeId(request, admin);
    const owned: string[] = [];
    try {
      const domain = testDomain('e1');
      const row = await addEmailDomain(request, domain.toUpperCase(), root, owned);
      expect(row.type).toBe(EMAIL_DOMAINS);
      expect(row.attributes.domain, 'lower case is folded').toBe(domain);
      expect(row.attributes.status).toBe('PENDING');
      expect(relatedIdOf(row, 'orgNode')).toBe(root);
      const proof = proofOf(row);
      expect(proof.recordName.endsWith(`.${domain}`), proof.recordName).toBe(true);
      expect(proof.recordValue).toMatch(/^kn-domain-verification=[A-Za-z0-9_-]{43}$/);
      expect(row.attributes.lastCheckedAt ?? null).toBeNull();
    } finally {
      await dropEmailDomains(request, owned);
    }
  });

  test('one row per domain per tenant', async ({ request }) => {
    // R3: a second add of the same domain, in any case and at any node, is 409 CONFLICT naming the row
    const types = shapeTypes('e2');
    await createShapeTypes(request, admin, types);
    const root = await ownRootNodeId(request, admin);
    const reseller = await createNode(request, admin, `reseller e2 ${RUN}`, types.reseller, root);
    const owned: string[] = [];
    try {
      const domain = testDomain('e2');
      const row = await addEmailDomain(request, domain, root, owned);
      for (const [again, node] of [[domain, root], [domain.toUpperCase(), reseller]] as const) {
        const result = await postEmailDomain(request, admin, again, node);
        if (result.status === 201) {
          owned.push(resourceOf(result).id);
        }
        const error = expectError(result, 409, 'CONFLICT');
        expect(error.meta?.id, 'the conflict names the row').toBe(row.id);
      }
      expectError(await postEmailDomain(request, admin, testDomain('e2b'), null), 400, 'required', '/data/relationships/orgNode');
    } finally {
      await dropEmailDomains(request, owned);
      await cleanUp(request, admin, [reseller], shapeTypeNames(types));
    }
  });

  test('two tenants may verify the same domain', async ({ request }) => {
    // R3, R10, C1: no conflict across tenants, both rows ACTIVE at once, each with its own token
    test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    test.skip(dnsStandIn === null, DNS_WAIT);
    const other = tenantB as NonNullable<typeof tenantB>;
    const rootA = await ownRootNodeId(request, admin);
    const rootB = await ownRootNodeId(request, other);
    const ownedA: string[] = [];
    const ownedB: string[] = [];
    const proofs: string[] = [];
    try {
      const domain = testDomain('e3');
      const a = await verifyEmailDomain(request, domain, rootA, ownedA, proofs);
      const b = await verifyEmailDomain(request, domain, rootB, ownedB, proofs, undefined, other);
      expect(proofOf(b).recordValue, 'each tenant gets its own token').not.toBe(proofOf(a).recordValue);
      expect((await emailDomainRow(request, a.id)).attributes.status, "tenant B's proof leaves tenant A's row ACTIVE").toBe('ACTIVE');
      expect((await emailDomainRow(request, b.id, other)).attributes.status).toBe('ACTIVE');
    } finally {
      await dropEmailDomains(request, ownedA);
      await dropEmailDomains(request, ownedB, other);
      await clearProofs(proofs);
    }
  });

  test('a domain that is not an ASCII host or is a public suffix is refused', async ({ request }) => {
    // R2: 10 R1's host rules (invalidHost), 10 R2's reserved list (reservedHost), an empty domain (required)
    const root = await ownRootNodeId(request, admin);
    const owned: string[] = [];
    const refuse = async (domain: string, code: string): Promise<void> => {
      const result = await postEmailDomain(request, admin, domain, root);
      if (result.status === 201) {
        owned.push(resourceOf(result).id);
      }
      expectError(result, 400, code, '/data/attributes/domain');
    };
    try {
      for (const domain of [
        'localhost',
        `trailing-${RUN}.mail.example.test.`,
        `*.wild-${RUN}.mail.example.test`,
        `user@at-${RUN}.mail.example.test`,
        `port-${RUN}.mail.example.test:25`,
        '192.0.2.10',
        `bücher-${RUN}.mail.example.test`,
        `under_score-${RUN}.mail.example.test`,
      ]) {
        await refuse(domain, 'invalidHost');
      }
      for (const domain of ['co.uk', 'github.io']) {
        await refuse(domain, 'reservedHost');
      }
      await refuse('', 'required');
    } finally {
      await dropEmailDomains(request, owned);
    }
  });

  test('a member neither adds nor reads email domains', async ({ request }) => {
    // R4: MANAGE_USERS writes; MANAGE_USERS or VIEW_SETUP reads (Standard User holds neither)
    test.skip(member === null, 'needs MEMBER_TOKEN');
    const caller = member as NonNullable<typeof member>;
    const root = await ownRootNodeId(request, admin);
    const owned: string[] = [];
    try {
      const refused = await postEmailDomain(request, caller, testDomain('e5'), root);
      if (refused.status === 201) {
        owned.push(resourceOf(refused).id);
      }
      expectError(refused, 403, 'FORBIDDEN');
      const row = await addEmailDomain(request, testDomain('e5b'), root, owned);
      expect([403, 404]).toContain((await getEmailDomain(request, caller, row.id)).status);
      expect([403, 404]).toContain((await postEmailCheck(request, caller, row.id)).status);
      expect([403, 404]).toContain((await call(request, caller, 'DELETE', `/api/${EMAIL_DOMAINS}/${row.id}`)).status);
      expect((await emailDomainRow(request, row.id)).attributes.status, 'the row is untouched').toBe('PENDING');
    } finally {
      await dropEmailDomains(request, owned);
    }
  });

  test('a domain moves to another node and keeps its status', async ({ request }) => {
    // R5: orgNode changes without a new proof; the status and the proof stay
    const types = shapeTypes('e6');
    await createShapeTypes(request, admin, types);
    const root = await ownRootNodeId(request, admin);
    const reseller = await createNode(request, admin, `reseller e6 ${RUN}`, types.reseller, root);
    const owned: string[] = [];
    const proofs: string[] = [];
    try {
      const row =
        dnsStandIn === null
          ? await addEmailDomain(request, testDomain('e6'), root, owned)
          : await verifyEmailDomain(request, testDomain('e6'), root, owned, proofs);
      const moved = await patchEmailDomain(request, row.id, {}, { orgNode: { data: { type: 'org-nodes', id: reseller } } });
      expectStatus(moved, 200);
      expect(relatedIdOf(resourceOf(moved), 'orgNode')).toBe(reseller);
      expect(resourceOf(moved).attributes.status, 'a move needs no new proof').toBe(row.attributes.status);
      expect(proofOf(resourceOf(moved)).recordValue).toBe(proofOf(row).recordValue);
    } finally {
      await dropEmailDomains(request, owned);
      await clearProofs(proofs);
      await cleanUp(request, admin, [reseller], shapeTypeNames(types));
    }
  });

  test('the domain is immutable', async ({ request }) => {
    // R5: domain is immutable; every server-written attribute is read-only
    const root = await ownRootNodeId(request, admin);
    const owned: string[] = [];
    try {
      const row = await addEmailDomain(request, testDomain('e7'), root, owned);
      expectError(await patchEmailDomain(request, row.id, { domain: testDomain('e7b') }), 400, 'immutable', '/data/attributes/domain');
      expectError(await patchEmailDomain(request, row.id, { status: 'ACTIVE' }), 400, 'readOnly', '/data/attributes/status');
      expectError(await patchEmailDomain(request, row.id, { lapsedReason: 'reserved' }), 400, 'readOnly', '/data/attributes/lapsedReason');
      const now = await emailDomainRow(request, row.id);
      expect(now.attributes.domain).toBe(testDomain('e7'));
      expect(now.attributes.status).toBe('PENDING');
    } finally {
      await dropEmailDomains(request, owned);
    }
  });

  test('a removed domain is gone with its checks', async ({ request }) => {
    // R6: 204 in any status, then 404; its checks go with it
    const root = await ownRootNodeId(request, admin);
    const owned: string[] = [];
    try {
      const row = await addEmailDomain(request, testDomain('e8'), root, owned);
      expectStatus(await postEmailCheck(request, admin, row.id), 201);
      expect((await emailChecksOf(request, row.id)).length, 'the check is listed').toBeGreaterThan(0);
      expectStatus(await call(request, admin, 'DELETE', `/api/${EMAIL_DOMAINS}/${row.id}`), 204);
      expectStatus(await getEmailDomain(request, admin, row.id), 404);
      expect(await emailChecksOf(request, row.id), 'its checks went with it').toEqual([]);
    } finally {
      await dropEmailDomains(request, owned);
    }
  });

  test('a node with an email domain is not deleted', async ({ request }) => {
    // R7: 409 IN_USE naming the email domain; the delete goes through once the domain is gone
    const types = shapeTypes('e9');
    await createShapeTypes(request, admin, types);
    const root = await ownRootNodeId(request, admin);
    const reseller = await createNode(request, admin, `reseller e9 ${RUN}`, types.reseller, root);
    const owned: string[] = [];
    try {
      const row = await addEmailDomain(request, testDomain('e9'), reseller, owned);
      const refused = expectError(await deleteNode(request, admin, reseller), 409, 'IN_USE');
      const dependants = JSON.stringify(refused.meta?.dependants);
      expect(dependants).toContain(row.id);
      expect(dependants).toContain(EMAIL_DOMAINS);
      await dropEmailDomains(request, owned);
      expectStatus(await deleteNode(request, admin, reseller), 204);
    } finally {
      await dropEmailDomains(request, owned);
      await cleanUp(request, admin, [reseller], shapeTypeNames(types));
    }
  });

  test('a check with the record activates the domain', async ({ request }) => {
    // R9: the proof beside other TXT values → VERIFIED, ACTIVE; the check is listed
    test.skip(dnsStandIn === null, DNS_WAIT);
    const root = await ownRootNodeId(request, admin);
    const owned: string[] = [];
    const proofs: string[] = [];
    try {
      const row = await addEmailDomain(request, testDomain('e10'), root, owned);
      const proof = proofOf(row);
      proofs.push(proof.recordName);
      await publishTxt(proof.recordName, 'v=spf1 -all');
      await publishTxt(proof.recordName, proof.recordValue);
      const check = await checkEmailUntil(request, row.id, 'VERIFIED');
      const now = await emailDomainRow(request, row.id);
      expect(now.attributes.status).toBe('ACTIVE');
      expect(now.attributes.lastCheckResult).toBe('VERIFIED');
      expect((await emailChecksOf(request, row.id)).map((c) => c.id)).toContain(check.id);
    } finally {
      await dropEmailDomains(request, owned);
      await clearProofs(proofs);
    }
  });

  test('a check without the record finds it missing', async ({ request }) => {
    // R9: another value at the name → RECORD_MISSING, the row stays PENDING, the check is listed
    test.skip(dnsStandIn === null, DNS_WAIT);
    const root = await ownRootNodeId(request, admin);
    const owned: string[] = [];
    const proofs: string[] = [];
    try {
      const row = await addEmailDomain(request, testDomain('e11'), root, owned);
      const proof = proofOf(row);
      proofs.push(proof.recordName);
      await clearTxt(proof.recordName);
      await publishTxt(proof.recordName, 'kn-domain-verification=not-this-rows-token');
      const check = await postEmailCheck(request, admin, row.id);
      expectStatus(check, 201);
      expect(resourceOf(check).attributes.result).toBe('RECORD_MISSING');
      expect((await emailDomainRow(request, row.id)).attributes.status).toBe('PENDING');
      expect((await emailChecksOf(request, row.id)).map((c) => c.id)).toContain(resourceOf(check).id);
    } finally {
      await dropEmailDomains(request, owned);
      await clearProofs(proofs);
    }
  });

  test('checks are throttled per domain', async ({ request }) => {
    // R9: a second check inside domains.check.min-interval-seconds is 429; another domain is not held up
    const root = await ownRootNodeId(request, admin);
    const owned: string[] = [];
    try {
      const row = await addEmailDomain(request, testDomain('e12'), root, owned);
      expectStatus(await postEmailCheck(request, admin, row.id), 201);
      expectError(await postEmailCheck(request, admin, row.id), 429, 'RATE_LIMIT_EXCEEDED');
      const other = await addEmailDomain(request, testDomain('e12b'), root, owned);
      expectStatus(await postEmailCheck(request, admin, other.id), 201);
    } finally {
      await dropEmailDomains(request, owned);
    }
  });

  test("a custom host's proof does not verify an email domain", async ({ request }) => {
    // R11: the host's TXT value at the shared name activates the host only; the email domain stays PENDING
    test.skip(dnsStandIn === null, DNS_WAIT);
    await checkDomainHeadroom(request);
    const root = await ownRootNodeId(request, admin);
    const hosts: string[] = [];
    const owned: string[] = [];
    const proofs: string[] = [];
    try {
      const name = testDomain('e13');
      const host = await addDomain(request, name, root, hosts);
      const email = await addEmailDomain(request, name, root, owned);
      expect(proofOf(email).recordValue, 'each row has its own token').not.toBe(proofOf(host).recordValue);
      proofs.push(proofOf(host).recordName, proofOf(email).recordName);
      await publishTxt(proofOf(host).recordName, proofOf(host).recordValue);
      await checkHostUntil(request, admin, host.id, 'VERIFIED');
      const check = await postEmailCheck(request, admin, email.id);
      expectStatus(check, 201);
      expect(resourceOf(check).attributes.result, "the host's value is not this row's proof").toBe('RECORD_MISSING');
      expect((await emailDomainRow(request, email.id)).attributes.status).toBe('PENDING');
    } finally {
      await dropEmailDomains(request, owned);
      await dropDomains(request, hosts);
      await clearProofs(proofs);
    }
  });

  test('signInMethod must be an oidc method at or above the domain', async ({ request }) => {
    // R23: a password method is 400 signInMethodKind; an unknown name is 400 reference; both at /data/attributes/signInMethod
    const root = await ownRootNodeId(request, admin);
    const owned: string[] = [];
    try {
      const password = await passwordMethodName(request);
      const kind = await postEmailDomain(request, admin, testDomain('e14'), root, password);
      if (kind.status === 201) {
        owned.push(resourceOf(kind).id);
      }
      expectError(kind, 400, 'signInMethodKind', '/data/attributes/signInMethod');
      const unknown = await postEmailDomain(request, admin, testDomain('e14b'), root, `no-such-method-${RUN}`);
      if (unknown.status === 201) {
        owned.push(resourceOf(unknown).id);
      }
      expectError(unknown, 400, 'reference', '/data/attributes/signInMethod');
      const row = await addEmailDomain(request, testDomain('e14c'), root, owned);
      expectError(await patchEmailDomain(request, row.id, { signInMethod: password }), 400, 'signInMethodKind', '/data/attributes/signInMethod');
    } finally {
      await dropEmailDomains(request, owned);
    }
  });

  test("another tenant's email domain is not found", async ({ request }) => {
    // R31, R9: by id, another tenant's row is 404 for a read, a change and a delete; a check naming it is 400 reference
    test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const other = tenantB as NonNullable<typeof tenantB>;
    const rootB = await ownRootNodeId(request, other);
    const ownedB: string[] = [];
    try {
      const row = await addEmailDomain(request, testDomain('e15'), rootB, ownedB, undefined, other);
      expectStatus(await getEmailDomain(request, admin, row.id), 404);
      expectStatus(await patchEmailDomain(request, row.id, {}), 404);
      expectError(await postEmailCheck(request, admin, row.id), 400, 'reference', '/data/relationships/domain');
      expectStatus(await call(request, admin, 'DELETE', `/api/${EMAIL_DOMAINS}/${row.id}`), 404);
      expect((await emailDomainRow(request, row.id, other)).attributes.status, 'untouched').toBe('PENDING');
    } finally {
      await dropEmailDomains(request, ownedB, other);
    }
  });
});
