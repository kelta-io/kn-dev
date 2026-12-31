/**
 * P9.14 — sessions across the gate tree (spec: kn-dev/specs/p9/14-gate.md → R29–R31). Kelta
 * Next suite, black-box. `pDual` holds System Administrator at A1 and at B1, two unrelated
 * subtrees: a switch moves every read, removing one assignment ends only its tokens, and a
 * suspended node ends its subtree's sessions and nothing else.
 *
 * Environment: support/org-tree.ts and support/sign-in.ts, and the switch client
 * (OIDC_SWITCH_CLIENT_ID, OIDC_SWITCH_REDIRECT_URI). Serial: R30 starts from R29's A1 binding.
 */
import { test, expect, type APIRequestContext } from '@playwright/test';

import { admin, checkHeadroom, expectStatus, patchNode, sleep, type Client } from '../support/org-tree';
import {
  asBearer,
  Browser,
  choose,
  claimId,
  claimsOf,
  deleteAssignment,
  issuer,
  oidcClient,
  pickerOf,
  redeem,
  REVOCATION_BOUND_MS,
  signIn,
  SIGN_IN_WAIT,
  statusOf,
  switchClient,
  SWITCH_WAIT,
  switchTo,
  within,
  type OidcClient,
} from '../support/sign-in';
import { searchIds, Socket } from '../support/surfaces';
import { forSlice } from '../support/slices';
import { bindAt, buildGateTree, expectedFor, gateIdsSeen, tearDownGate, type GateTree, type Vantage } from '../support/gate-tree';
import { poll } from '../support/async';

/** The revocation bound plus a socket's round trip (spec p2/02). */
const CLOSE_BOUND_MS = REVOCATION_BOUND_MS + 5_000;
/** Past the second boundary after a suspension, for the clocks of the runner and the server. */
const SECOND_MARGIN_MS = 500;

test.describe('P9.14 gate sessions', forSlice('p9/14'), () => {
  test.describe.configure({ mode: 'serial', timeout: 600_000 });
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);
  test.skip(switchClient === null, SWITCH_WAIT);

  let tree: GateTree | undefined;
  const t = (): GateTree => tree as GateTree;
  const sockets: Socket[] = [];
  /** R29's live A1 binding, through the switch client. */
  let a1Access = '';
  let refreshToken = '';

  async function reads(request: APIRequestContext, client: Client, v: Vantage): Promise<void> {
    expect(await gateIdsSeen(request, t(), client), `${client.label} lists reach(${v})`).toEqual(expectedFor(t(), 'gateCol', v));
    const known = new Set(expectedFor(t(), 'gateCol', 'root'));
    const expected = expectedFor(t(), 'gateCol', v);
    const hits = await poll(
      async () => (await searchIds(request, client, t().word)).filter((id) => known.has(id)).sort(),
      (ids) => JSON.stringify(ids) === JSON.stringify(expected),
      30_000,
    );
    expect(hits, `${client.label} finds reach(${v})`).toEqual(expected);
  }

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(600_000);
    await checkHeadroom(request);
    tree = await buildGateTree(playwright, request, 'ses');
  });

  test.afterEach(() => {
    for (const socket of sockets.splice(0)) socket.close();
  });

  test.afterAll(async ({ request }) => {
    test.setTimeout(600_000);
    await patchNode(request, admin, t().nodes.A2, { status: 'ACTIVE' });
    await tearDownGate(request, tree);
  });

  test('a switch from A1 to B1 and back moves every read and ends the old token and socket', async ({ playwright, request }) => {
    // R29
    const client = switchClient as OidcClient;
    const atA1 = t().assignments.get('pDual@A1') as string;
    const atB1 = t().assignments.get('pDual@B1') as string;
    const browser = await Browser.open(playwright);
    try {
      const { stop, flow } = await signIn(browser, client, t().people.pDual, { prompt: 'select_account' });
      expect(pickerOf(stop.page), 'two assignments: the picker').not.toBeNull();
      const tokens = await redeem(request, await choose(browser, stop.page, client, atA1), flow);
      expect(claimsOf(tokens.accessToken).org_assignment).toBe(claimId(atA1));
      expect(tokens.refreshToken, 'the switch client issues a refresh token').not.toBeNull();
      const first = asBearer(tokens.accessToken, 'pDual at A1 (switch client)');
      await reads(request, first, 'A1');
      const socket = await Socket.subscribed(first, t().gateCol);
      sockets.push(socket);

      const toB1 = await switchTo(request, client, tokens.refreshToken as string, atB1);
      expect(toB1.status, JSON.stringify(toB1.json)).toBe(200);
      const b1Access = String(toB1.json.access_token);
      expect(claimsOf(b1Access).org_assignment).toBe(claimId(atB1));
      await reads(request, asBearer(b1Access, 'pDual at B1 (switched)'), 'B1');
      expect(await within(async () => (await statusOf(request, tokens.accessToken, '/api/me')) === 401), 'the A1 token ends').toBe(true);
      expect(await socket.closeCode('the A1 socket', CLOSE_BOUND_MS), 'the A1 socket closes').toBeGreaterThan(0);

      const back = await switchTo(request, client, String(toB1.json.refresh_token), atA1);
      expect(back.status, JSON.stringify(back.json)).toBe(200);
      a1Access = String(back.json.access_token);
      refreshToken = String(back.json.refresh_token);
      expect(claimsOf(a1Access).org_assignment).toBe(claimId(atA1));
      await reads(request, asBearer(a1Access, 'pDual back at A1'), 'A1');
    } finally {
      await browser.dispose();
    }
  });

  test('removing the B1 assignment ends B1 and keeps A1', async ({ playwright, request }) => {
    // R30
    expect(a1Access, 'R29 left a live A1 binding').not.toBe('');
    const atA1 = t().assignments.get('pDual@A1') as string;
    const atB1 = t().assignments.get('pDual@B1') as string;
    const b1 = await bindAt(playwright, request, t().people.pDual, atB1, 'pDual at B1 (fresh)');
    expect(await statusOf(request, b1.token, '/api/me')).toBe(200);
    expectStatus(await deleteAssignment(request, atB1), 204);
    expect(await within(async () => (await statusOf(request, b1.token, '/api/me')) === 401), 'the B1 token ends').toBe(true);
    expect(await statusOf(request, t().clients.B1.token, '/api/me'), "the gate's own B1 vantage ends too").toBe(401);
    await reads(request, asBearer(a1Access, 'pDual at A1'), 'A1');
    const switched = await switchTo(request, switchClient as OidcClient, refreshToken, atB1);
    expect(switched.status, JSON.stringify(switched.json)).toBe(400);
    expect(switched.json.error).toBe('invalid_target');
    const browser = await Browser.open(playwright);
    try {
      const { stop, flow } = await signIn(browser, oidcClient as OidcClient, t().people.pDual);
      expect(pickerOf(stop.page), 'one live assignment: no picker').toBeNull();
      const tokens = await redeem(request, stop, flow);
      expect(claimsOf(tokens.accessToken).org_assignment).toBe(claimId(atA1));
    } finally {
      await browser.dispose();
    }
  });

  test('suspending A2 ends A2 and A2-dept and nothing else, and reactivation restores them', async ({ playwright, request }) => {
    // R31
    const inside = { A2: t().clients.A2, 'A2-dept': t().clients['A2-dept'] };
    const outside = { A: t().clients.A, A1: t().clients.A1, B: t().clients.B };
    const insideSockets: Socket[] = [];
    for (const client of Object.values(inside)) {
      const socket = await Socket.subscribed(client, t().gateCol);
      insideSockets.push(socket);
      sockets.push(socket);
    }
    for (const client of Object.values(inside)) expect(await statusOf(request, client.token, '/api/me')).toBe(200);
    expectStatus(await patchNode(request, admin, t().nodes.A2, { status: 'SUSPENDED' }), 200);
    const suspendedAt = Date.now();
    try {
      for (const [v, client] of Object.entries(inside)) {
        expect(await within(async () => (await statusOf(request, client.token, '/api/me')) === 401), `${v}'s token ends`).toBe(true);
      }
      for (const socket of insideSockets) {
        expect(await socket.closeCode('a socket under A2', CLOSE_BOUND_MS)).toBeGreaterThan(0);
      }
      for (const [v, client] of Object.entries(outside)) {
        expect(await statusOf(request, client.token, '/api/me'), `${v} keeps working`).toBe(200);
      }
      const browser = await Browser.open(playwright);
      try {
        const { stop } = await signIn(browser, oidcClient as OidcClient, t().people.pDept);
        expect(stop.callback, `a redirect to the client: ${stop.page.text.slice(0, 300)}`).not.toBeNull();
        expect(stop.callback!.searchParams.get('error')).toBe('access_denied');
      } finally {
        await browser.dispose();
      }
    } finally {
      expectStatus(await patchNode(request, admin, t().nodes.A2, { status: 'ACTIVE' }), 200);
    }
    // p9/02 R34: a cutoff compares in whole seconds and a binding in the cutoff's second is dead
    // (fails closed), so the re-sign-in waits out the suspension's second, with room for skew.
    await sleep(Math.max(0, (Math.floor(suspendedAt / 1000) + 1) * 1000 + SECOND_MARGIN_MS - Date.now()));
    const again = await bindAt(playwright, request, t().people.pDept, t().assignments.get('pDept@A2-dept') as string, 'pDept again');
    await reads(request, again, 'A2-dept');
  });
});

