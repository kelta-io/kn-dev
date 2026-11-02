/**
 * P2.01 — personal access tokens at the edge (spec: kn-dev/specs/p2/01-pats.md, Edge, Route
 * policy, R1, R9, R13–R15, C2, C5, C11, C13). Amends spec p1/10 → Credentials → PATs.
 *
 * Kelta Next only. PAT auth's contract cases are ../../../api/tests/edge/pat.spec.ts (`@contract`,
 * which run on today's Kelta first); these pin Kelta Next's details: the refusal per check, the
 * per-tenant lookup (C5: another tenant's token is "Invalid or expired token"), the
 * credential-issuance policy (C2), batched last-used stamps (C11) and the retired validate route
 * (C13). Every refusal is `401` `UNAUTHORIZED` with `WWW-Authenticate: Bearer
 * error="invalid_token"` (spec p1/10 C6).
 *
 * Status (2026-11-02): not yet run. Every case is tagged `@p2-01` and skips until slice p2/01
 * lands (`forSlice('p2/01')`, ../support/slices.ts); then they are expected to fail until the
 * slice is built.
 *
 * The cases mint tokens as the tenant A admin (and tenant B's) through `POST /api/me/tokens` and
 * revoke every one at the end, so the admin stays under `pat.max-live-per-user`. Tokens are never
 * printed. Environment: ../support/edge.ts; the last-used case also needs PLATFORM_BASE_URL,
 * PLATFORM_TOKEN and ALLOW_MUTATION=1 (it sets a platform value and removes it).
 */
import { createHash, randomBytes } from 'node:crypto';
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  ALLOW_MUTATION,
  REVOCATION_BOUND_MS,
  SETTLE_MS,
  WAITS,
  admin,
  anonymous,
  expectEdgeError,
  gateOnEdgeSlices,
  isRecord,
  need,
  optional,
  platform,
  send,
  show,
  sleep,
  tenantB,
  withToken,
  type Client,
  type Reply,
} from '../support/edge';
import { forSlice } from '../support/slices';

// ---------------------------------------------------------------------------------------------
// What the stack has built
// ---------------------------------------------------------------------------------------------

// Phase 1's slices this suite needs; slice p2/01 itself is the describe's forSlice('p2/01').
gateOnEdgeSlices();

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

const REFUSED = 'Invalid or expired token';
const LETTERS = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789';

interface Minted {
  readonly id: string;
  readonly token: string;
  readonly owner: Client;
}

const minted: Minted[] = [];

test.afterAll(async ({ request }) => {
  for (const pat of minted.splice(0)) {
    await send(request, pat.owner, 'DELETE', `/api/me/tokens/${pat.id}`);
  }
});

/** A well-formed token no one minted: `klt_` plus 40 letters and digits. */
function guess(): string {
  return `klt_${[...randomBytes(40)].map((byte) => LETTERS[byte % LETTERS.length]).join('')}`;
}

function inSeconds(seconds: number): string {
  return new Date(Date.now() + seconds * 1000).toISOString();
}

/** `POST /api/me/tokens` as `owner`; the token is kept for the cleanup and never printed. */
async function mint(request: APIRequestContext, owner: Client, expiresInSeconds = 86_400): Promise<Minted> {
  const name = `acc-p201-edge-${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
  const reply = await send(request, owner, 'POST', '/api/me/tokens', {
    body: { data: { type: 'personal-access-tokens', attributes: { name, expiresAt: inSeconds(expiresInSeconds) } } },
    contentType: 'application/vnd.api+json',
  });
  expect(reply.status, reply.status === 201 ? '' : show(reply)).toBe(201);
  const data = isRecord(reply.body.data) ? reply.body.data : {};
  const attributes = isRecord(data.attributes) ? data.attributes : {};
  const pat = { id: String(data.id), token: String(attributes.token), owner };
  minted.push(pat);
  return pat;
}

async function revoke(request: APIRequestContext, pat: Minted): Promise<void> {
  const reply = await send(request, pat.owner, 'DELETE', `/api/me/tokens/${pat.id}`);
  expect(reply.status, show(reply)).toBe(204);
}

function asPat(owner: Client, pat: Minted): Client {
  return withToken(owner, pat.token, `a PAT of ${owner.label}`);
}

/** A PAT refusal: 401, the detail, and the RFC 6750 challenge (spec p1/10 C6). */
function expectRefused(reply: Reply, detail: string): void {
  expectEdgeError(reply, 401, 'UNAUTHORIZED', detail);
  expect(reply.headers['www-authenticate'] ?? '', show(reply)).toContain('error="invalid_token"');
}

/** Polls `check` every 200 ms until it holds or `ms` passes. */
async function within(ms: number, what: string, check: () => Promise<boolean>): Promise<void> {
  const deadline = Date.now() + ms;
  while (!(await check())) {
    if (Date.now() > deadline) {
      throw new Error(`${what}: not within ${ms} ms`);
    }
    await sleep(200);
  }
}

// ---------------------------------------------------------------------------------------------
// Cases
// ---------------------------------------------------------------------------------------------

test.describe('personal access tokens at the edge', forSlice('p2/01'), () => {
  test('a token of another shape is 401', async ({ request }) => {
    // spec Edge step 1, R1: a klt_ token is klt_ plus exactly 40 letters and digits
    const real = await mint(request, admin);
    const body = real.token.slice(4);
    for (const [label, token] of [
      ['an empty PAT', 'klt_'],
      ['a short PAT', `klt_${body.slice(1)}`],
      ['a long PAT', `${real.token}A`],
      ['a PAT with a dash', `klt_${body.slice(1)}-`],
      ['a PAT with an underscore', `klt_${body.slice(1)}_`],
    ]) {
      expectRefused(await send(request, withToken(admin, token, label), 'GET', '/api/me/identity'), REFUSED);
    }
  });

  test('an unknown PAT is 401 Invalid or expired token', async ({ request }) => {
    // spec Edge step 3, R15: a lookup that finds nothing; the negative cache answers the same
    const token = guess();
    for (let i = 0; i < 2; i += 1) {
      expectRefused(await send(request, withToken(admin, token, 'an unknown PAT'), 'GET', '/api/me/identity'), REFUSED);
    }
    expectRefused(await send(request, withToken(admin, guess(), 'an unknown PAT'), 'GET', '/api/collections'), REFUSED);
  });

  test('a PAT reaches core as its owner', async ({ request }) => {
    // spec Edge step 6, R13: the assertion's sub is the owner (amr pat); the same identity as
    // the owner's access token
    const own = await send(request, admin, 'GET', '/api/me/identity');
    expect(own.status, show(own)).toBe(200);
    const pat = await mint(request, admin);
    const viaPat = await send(request, asPat(admin, pat), 'GET', '/api/me/identity');
    expect(viaPat.status, show(viaPat)).toBe(200);
    expect(viaPat.body.userId).toBe(own.body.userId);
    expect(viaPat.body.profileId).toBe(own.body.profileId);
    // A forged assertion header is stripped as for any caller (spec p1/10).
    const forged = await send(request, asPat(admin, pat), 'GET', '/api/me/identity', {
      headers: { 'Kn-Assertion': 'forged' },
    });
    expect(forged.status, show(forged)).toBe(200);
    expect(forged.body.userId).toBe(own.body.userId);
  });

  test('a revoked PAT is 401 Token has been revoked', async ({ request }) => {
    // spec Edge steps 2 and 9, R9, C6: the marker is checked first and evicts the cached entry
    const pat = await mint(request, admin);
    const before = await send(request, asPat(admin, pat), 'GET', '/api/me/identity');
    expect(before.status, show(before)).toBe(200);
    await revoke(request, pat);
    await within(REVOCATION_BOUND_MS + SETTLE_MS, 'the revoked PAT is refused', async () => {
      return (await send(request, asPat(admin, pat), 'GET', '/api/me/identity')).status === 401;
    });
    expectRefused(await send(request, asPat(admin, pat), 'GET', '/api/me/identity'), 'Token has been revoked');
  });

  test('an expired PAT is 401 Token has expired', async ({ request }) => {
    // spec Edge step 4, R15: checked on every request against the cached expiresAt
    const pat = await mint(request, admin, 4);
    const before = await send(request, asPat(admin, pat), 'GET', '/api/me/identity');
    expect(before.status, show(before)).toBe(200);
    await sleep(5_000);
    expectRefused(await send(request, asPat(admin, pat), 'GET', '/api/me/identity'), 'Token has expired');
  });

  test("another tenant's PAT is 401 Invalid or expired token", async ({ request }) => {
    // spec Edge step 5, C5: looked up in the URL's tenant only, so it is not found there
    const otherTenant = need(tenantB, WAITS.tenantB);
    const pat = await mint(request, otherTenant);
    const home = await send(request, asPat(otherTenant, pat), 'GET', '/api/me/identity');
    expect(home.status, show(home)).toBe(200);
    expectRefused(await send(request, asPat(admin, pat), 'GET', '/api/me/identity'), REFUSED);
    // Still good at home: the refusal elsewhere cached nothing for tenant B.
    const again = await send(request, asPat(otherTenant, pat), 'GET', '/api/me/identity');
    expect(again.status, show(again)).toBe(200);
  });

  test('the last use is stamped', async ({ request }) => {
    // spec Edge step 8, R14, C11: one batch per edge.pat.last-used-window-seconds
    const platformAdmin = need(ALLOW_MUTATION ? platform : null, 'sets a platform value; needs PLATFORM_BASE_URL, PLATFORM_TOKEN and ALLOW_MUTATION=1');
    const setting = '/api/admin/settings/edge.pat.last-used-window-seconds/platform';
    const put = await send(request, platformAdmin, 'PUT', setting, {
      body: { data: { type: 'setting-values', attributes: { value: 10 } } },
      contentType: 'application/vnd.api+json',
    });
    expect(put.status, show(put)).toBe(200);
    try {
      await sleep(SETTLE_MS);
      const pat = await mint(request, admin);
      const unused = await lastUsedAt(request, pat);
      expect(unused, 'a new token was never used').toBeNull();
      const used = await send(request, asPat(admin, pat), 'GET', '/api/me/identity');
      expect(used.status, show(used)).toBe(200);
      const usedAt = Date.now();
      await within(10_000 * 2 + SETTLE_MS, 'lastUsedAt is stamped', async () => (await lastUsedAt(request, pat)) !== null);
      const stamped = Date.parse(String(await lastUsedAt(request, pat)));
      expect(stamped).toBeGreaterThanOrEqual(usedAt - 5_000);
      expect(stamped).toBeLessThanOrEqual(Date.now() + 5_000);
    } finally {
      const removed = await send(request, platformAdmin, 'DELETE', setting);
      expect(removed.status, show(removed)).toBe(204);
    }
  });

  test('a credential-issuance route refuses a PAT', async ({ request }) => {
    // spec Route policy, C2: pat-no-credential-issuance over the tag credential-issuance
    const pat = await mint(request, admin);
    const caller = asPat(admin, pat);
    const body = { data: { type: 'personal-access-tokens', attributes: { name: 'from a PAT', expiresAt: inSeconds(3600) } } };
    expectEdgeError(
      await send(request, caller, 'POST', '/api/me/tokens', { body, contentType: 'application/vnd.api+json' }),
      403,
      'FORBIDDEN',
      'Access denied',
    );
    const self = await send(request, admin, 'GET', '/api/me/identity');
    expectEdgeError(
      await send(request, caller, 'POST', `/api/admin/users/${String(self.body.userId)}/tokens`, {
        body,
        contentType: 'application/vnd.api+json',
      }),
      403,
      'FORBIDDEN',
      'Access denied',
    );
    // Only POST carries the tag: the list falls to core.api and answers.
    const list = await send(request, caller, 'GET', '/api/me/tokens');
    expect(list.status, show(list)).toBe(200);

    // The issuer's claim-link route carries the tag too (kn-identity's routes.json).
    const issuer = optional('OIDC_ISSUER');
    if (issuer !== null) {
      const atIssuer = withToken({ label: 'tenant A issuer', base: issuer.replace(/\/+$/, ''), token: null }, pat.token, 'a PAT at the issuer');
      expectEdgeError(
        await send(request, atIssuer, 'POST', '/claim-links', {
          body: { data: { type: 'claim-links', attributes: { userId: String(self.body.userId) } } },
          contentType: 'application/vnd.api+json',
        }),
        403,
        'FORBIDDEN',
        'Access denied',
      );
    }
  });

  test('the validate route is gone', async ({ request }) => {
    // spec C13: today's public GET /api/me/tokens/validate/{tokenHash} has no Kelta Next route
    const pat = await mint(request, admin);
    const hash = createHash('sha256').update(pat.token).digest('hex');
    const anonymousReply = await send(request, anonymous, 'GET', `/api/me/tokens/validate/${hash}`);
    expectEdgeError(anonymousReply, 401, 'UNAUTHORIZED', 'Missing Authorization header');
    const signedIn = await send(request, admin, 'GET', `/api/me/tokens/validate/${hash}`);
    expect(signedIn.status, show(signedIn)).toBe(404);
    expect(signedIn.text.includes(pat.id), 'no token data').toBe(false);
  });
});

async function lastUsedAt(request: APIRequestContext, pat: Minted): Promise<unknown> {
  const reply = await send(request, pat.owner, 'GET', '/api/me/tokens');
  expect(reply.status, show(reply)).toBe(200);
  const rows = Array.isArray(reply.body.data) ? reply.body.data.filter(isRecord) : [];
  const row = rows.find((item) => item.id === pat.id);
  expect(row, 'the minted token is listed').toBeDefined();
  return isRecord(row?.attributes) ? (row.attributes.lastUsedAt ?? null) : null;
}
