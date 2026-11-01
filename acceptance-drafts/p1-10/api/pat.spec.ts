/**
 * P1.10 — personal access tokens at the edge (spec: kn-dev/specs/p1/10-edge.md, R2, R6, Q1).
 *
 * `@contract` (inventory `edge.pat-auth`: "a PAT authenticates; a revoked PAT answers 401"). They
 * run on today's Kelta now (KN_TARGET=reference). On Kelta Next they skip until the PAT slice
 * lands (spec Q1, decided 2026-11-01: Phase 2, and the Phase 1 gate has no PAT row); set
 * KN_PATS=1 then. In Phase 1 Kelta Next answers every `klt_` token `401`. Bodies differ
 * on purpose (today `{"error": {…}}`, Kelta Next the envelope, spec C5): the cases check status
 * only. Every minted PAT is revoked at the end.
 * Status: not yet run. Environment: see ../support.ts.
 */
import { test, expect } from '@playwright/test';
import {
  PATS_BUILT,
  WAITS,
  admin,
  eventually,
  mintPat,
  need,
  revokePat,
  send,
  show,
  tenantB,
  unique,
  withToken,
} from '../support';

test.describe('personal access tokens', () => {
  test.beforeEach(() => {
    test.skip(!PATS_BUILT, WAITS.pats);
  });

  test('a PAT authenticates as its owner', { tag: '@contract' }, async ({ request }) => {
    // spec R6
    const own = await send(request, admin, 'GET', '/api/me/identity');
    expect(own.status, show(own)).toBe(200);
    const pat = await mintPat(request, admin);
    try {
      const reply = await send(request, withToken(admin, pat.token, 'PAT'), 'GET', '/api/me/identity');
      expect(reply.status, show(reply)).toBe(200);
      expect(reply.body.userId, show(reply)).toBe(own.body.userId);
    } finally {
      await revokePat(request, admin, pat.id);
    }
  });

  test('an unknown PAT is 401', { tag: '@contract' }, async ({ request }) => {
    // spec R6: unknown → 401 (detail "Invalid or expired token" on both stacks, body shape differs)
    const fake = `klt_${unique('nosuch').replace(/[^a-z0-9]/g, '').padEnd(40, '0').slice(0, 40)}`;
    const reply = await send(request, withToken(admin, fake, 'unknown PAT'), 'GET', '/api/me/identity');
    expect(reply.status, show(reply)).toBe(401);
  });

  test('a revoked PAT is 401', { tag: '@contract' }, async ({ request }) => {
    // spec R6, C17: revocation reaches the edge within SETTLE_MS (today: at once)
    const pat = await mintPat(request, admin);
    const asPat = withToken(admin, pat.token, 'PAT');
    expect((await send(request, asPat, 'GET', '/api/me/identity')).status).toBe(200);
    const revoked = await revokePat(request, admin, pat.id);
    expect([200, 204], show(revoked)).toContain(revoked.status);
    await eventually('the revoked PAT is refused', async () => (await send(request, asPat, 'GET', '/api/me/identity')).status === 401);
  });

  test("a PAT is refused on another tenant's slug", { tag: '@contract' }, async ({ request }) => {
    // spec R2
    const other = need(tenantB, WAITS.tenantB);
    const pat = await mintPat(request, admin);
    try {
      const reply = await send(request, withToken(other, pat.token, 'tenant A PAT at tenant B'), 'GET', '/api/me/identity');
      expect(reply.status, show(reply)).toBe(401);
    } finally {
      await revokePat(request, admin, pat.id);
    }
  });
});
