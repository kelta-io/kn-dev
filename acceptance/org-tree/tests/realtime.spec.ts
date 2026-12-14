/**
 * P9.05 — the realtime socket at a node (spec: kn-dev/specs/p9/05-read-surfaces.md → §2 R2,
 * R17–R21). Kelta Next suite, black-box.
 * Environment: support/org-tree.ts and support/sign-in.ts (OIDC_ISSUER, OIDC_CLIENT_ID and
 * OIDC_REDIRECT_URI required; the switch case also OIDC_SWITCH_CLIENT_ID and
 * OIDC_SWITCH_REDIRECT_URI).
 *
 * A negative ("does not hear") is checked by ordering: the case writes the records the socket
 * must not hear first, then one it must hear; once that one arrives, and SETTLE_MS more, none of
 * the earlier ones may have arrived.
 */
import { test, expect, type APIRequestContext } from '@playwright/test';

import { admin, call, checkHeadroom, expectStatus, moveNode, RUN, SETTLE_MS, sleep, type Client } from '../support/org-tree';
import { ADMIN_PROFILE, clientFor, patchRecord, toNode, type Collection } from '../support/reach';
import {
  assign,
  Browser,
  choose,
  deleteAssignment,
  issuer,
  oidcClient,
  patchAssignment,
  pickerOf,
  profileIdOf,
  redeem,
  REVOCATION_BOUND_MS,
  signIn,
  SIGN_IN_WAIT,
  switchClient,
  SWITCH_WAIT,
  switchTo,
  asBearer,
} from '../support/sign-in';
import { forSlice } from '../support/slices';
import { buildSurfaces, nodeId, recordAt, Socket, tearDownSurfaces, type NodeName, type Surfaces } from '../support/surfaces';

/** The revocation sweep's bound plus a socket's round trip (spec p2/02). */
const CLOSE_BOUND_MS = REVOCATION_BOUND_MS + 5_000;

test.describe('P9.05 realtime at a node', forSlice('p9/05'), () => {
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let surfaces: Surfaces | undefined;
  const made: { collection: Collection; id: string }[] = [];
  const sockets: Socket[] = [];

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(300_000);
    await checkHeadroom(request);
    surfaces = await buildSurfaces(playwright, request, 'rt');
  });

  test.afterEach(async ({ request }) => {
    for (const socket of sockets.splice(0)) socket.close();
    for (const { collection, id } of made.splice(0)) {
      await call(request, admin, 'DELETE', `/api/${collection.name}/${id}`);
    }
  });

  test.afterAll(async ({ request }) => {
    await tearDownSurfaces(request, surfaces);
  });

  function s(): Surfaces {
    return surfaces as Surfaces;
  }

  async function socketFor(client: Client, ...collections: Collection[]): Promise<Socket> {
    const socket = await Socket.subscribed(client, ...collections);
    sockets.push(socket);
    return socket;
  }

  /** The root admin writes a record of `collection` at `node`; returns its id. */
  async function write(request: APIRequestContext, collection: Collection, node: NodeName, tag: string): Promise<string> {
    const id = await recordAt(request, collection, `rt ${tag} ${RUN}`, nodeId(s().tree, node));
    made.push({ collection, id });
    return id;
  }

  /** Waits for `heard`, then SETTLE_MS, and checks that none of `unheard` arrived. */
  async function hearsOnly(socket: Socket, heard: readonly string[], unheard: readonly string[]): Promise<void> {
    for (const id of heard) await socket.hear(id, 'CREATED');
    await sleep(SETTLE_MS);
    const got = socket.heard();
    for (const id of unheard) expect(got, `${id} is out of reach`).not.toContain(id);
  }

  test('a socket at a node opens and subscribes', async () => {
    // R17: the handshake is reach; a subscribe is a list read at the binding
    const socket = await socketFor(s().atA1, s().nodeCol, s().upCol, s().sharedCol);
    expect(socket.open).toBe(true);
  });

  test('a root collection is refused at subscribe', async () => {
    // R2: the refusal frame of a collection the caller may not list (p2/02)
    const socket = await socketFor(s().atA1);
    for (const collection of ['users', 'org-nodes']) {
      const reply = await socket.subscribeReply(collection);
      expect(reply, collection).toMatchObject({ type: 'error', code: 'FORBIDDEN', collection });
    }
    expect(socket.open, 'a refused subscribe leaves the socket open').toBe(true);
  });

  test('a socket at A1 hears A1, not A2, B or A', async ({ request }) => {
    // R19: reach from the closure at delivery
    const socket = await socketFor(s().atA1, s().nodeCol);
    const unheard = [await write(request, s().nodeCol, 'A2', 'a2'), await write(request, s().nodeCol, 'B', 'b'), await write(request, s().nodeCol, 'A', 'a'), await write(request, s().nodeCol, 'root', 'root')];
    await hearsOnly(socket, [await write(request, s().nodeCol, 'A1', 'a1')], unheard);
  });

  test('a socket at A hears its subtree', async ({ request }) => {
    // R19: an ancestor hears its descendants' records
    const socket = await socketFor(s().atA, s().nodeCol);
    const unheard = [await write(request, s().nodeCol, 'B', 'b'), await write(request, s().nodeCol, 'root', 'root')];
    const heard = [await write(request, s().nodeCol, 'A', 'a'), await write(request, s().nodeCol, 'A1', 'a1'), await write(request, s().nodeCol, 'A2', 'a2')];
    await hearsOnly(socket, heard, unheard);
  });

  test('down-and-up hears the ancestor', async ({ request }) => {
    // R19: a (E, S) closure row admits a down-and-up image; a sibling's still does not
    const socket = await socketFor(s().atA1, s().upCol);
    const unheard = [await write(request, s().upCol, 'A2', 'a2'), await write(request, s().upCol, 'B', 'b')];
    const heard = [await write(request, s().upCol, 'root', 'root'), await write(request, s().upCol, 'A', 'a'), await write(request, s().upCol, 'A1', 'a1')];
    await hearsOnly(socket, heard, unheard);
  });

  test('a tenant collection is heard everywhere', async ({ request }) => {
    // R19: a tenant collection needs no probe
    const atA = await socketFor(s().atA, s().sharedCol);
    const atA1 = await socketFor(s().atA1, s().sharedCol);
    const id = await write(request, s().sharedCol, 'root', 'shared');
    await atA.hear(id, 'CREATED');
    await atA1.hear(id, 'CREATED');
  });

  test('out-of-reach updates and deletes are not heard', async ({ request }) => {
    // R19 (reviewer bot S8): both images out of reach admit nothing, a delete included
    const socket = await socketFor(s().atA1, s().nodeCol);
    const outside = [await write(request, s().nodeCol, 'A2', 'u2'), await write(request, s().nodeCol, 'B', 'ub'), await write(request, s().nodeCol, 'A', 'ua')];
    const inside = await write(request, s().nodeCol, 'A1', 'ui');
    await socket.hear(inside, 'CREATED');
    for (const id of outside) {
      expectStatus(await patchRecord(request, admin, s().nodeCol, id, { name: `rt changed ${RUN}` }), 200);
    }
    for (const id of outside) {
      expectStatus(await call(request, admin, 'DELETE', `/api/${s().nodeCol.name}/${id}`), 204);
    }
    expectStatus(await patchRecord(request, admin, s().nodeCol, inside, { name: `rt marker ${RUN}` }), 200);
    await socket.hear(inside, 'UPDATED');
    await sleep(SETTLE_MS);
    for (const id of outside) expect(socket.heard(), `${id} stayed out of reach`).not.toContain(id);
  });

  test('a record moved in from B is heard', async ({ request }) => {
    // R19, R21(e): the old image is out of reach, the new one in, so the UPDATED is delivered
    const socket = await socketFor(s().atA1, s().nodeCol);
    const id = await write(request, s().nodeCol, 'B', 'in');
    expectStatus(await patchRecord(request, admin, s().nodeCol, id, {}, toNode(s().tree.a1)), 200);
    await socket.hear(id, 'UPDATED');
    expect(socket.heard().filter((heard) => heard === id).length, 'the create at B was not heard').toBe(0);
  });

  test('a moved record is heard at both nodes, then only the new', async ({ request }) => {
    // R21(e), R18: one person, two bindings, decided apart
    const atA = await socketFor(s().atA, s().nodeCol);
    const atA1 = await socketFor(s().atA1, s().nodeCol);
    const id = await write(request, s().nodeCol, 'A1', 'mv');
    await atA.hear(id, 'CREATED');
    await atA1.hear(id, 'CREATED');
    expectStatus(await patchRecord(request, admin, s().nodeCol, id, {}, toNode(s().tree.a2)), 200);
    await atA.hear(id, 'UPDATED');
    await atA1.hear(id, 'UPDATED');
    expectStatus(await patchRecord(request, admin, s().nodeCol, id, { name: `rt mv2 ${RUN}` }), 200);
    await atA.hear(id, 'UPDATED');
    await sleep(SETTLE_MS);
    expect(atA1.heard(), 'the record left A1').not.toContain(id);
  });

  test('a node move changes what a socket hears, without closing it', async ({ request }) => {
    // R21(d): the next event is decided on the moved closure; the socket stays open
    const socket = await socketFor(s().atA, s().nodeCol);
    expectStatus(await moveNode(request, admin, s().tree.a2, s().tree.b), 200);
    try {
      const away = await write(request, s().nodeCol, 'A2', 'away');
      await hearsOnly(socket, [await write(request, s().nodeCol, 'A1', 'still')], [away]);
      expect(socket.open, 'a move closes nothing').toBe(true);
    } finally {
      expectStatus(await moveNode(request, admin, s().tree.a2, s().tree.a), 200);
    }
    await socket.hear(await write(request, s().nodeCol, 'A2', 'back'), 'CREATED');
  });

  test('a suspended assignment closes the socket', async ({ playwright, request }) => {
    // R21(b): 4001 through kn.inval.principal (02 R32)
    const profile = await profileIdOf(request, ADMIN_PROFILE);
    const atBId = await assign(request, s().person.id, s().tree.b, profile);
    try {
      const atB = await clientFor(playwright, request, s().person, atBId, 'person at B');
      const socket = await socketFor(atB, s().nodeCol);
      expectStatus(await patchAssignment(request, atBId, { status: 'SUSPENDED' }), 200);
      expect(await socket.closeCode('suspended assignment', CLOSE_BOUND_MS)).toBe(4001);
    } finally {
      await deleteAssignment(request, atBId);
    }
  });

  test('a switch closes the old binding\'s socket', async ({ playwright, request }) => {
    // R21(a): the switch revokes the old access tokens; the revocation sweep closes 4001
    test.skip(switchClient === null, SWITCH_WAIT);
    const client = switchClient!;
    const browser = await Browser.open(playwright);
    try {
      const { stop, flow } = await signIn(browser, client, s().person, { prompt: 'select_account' });
      expect(pickerOf(stop.page), 'the picker').not.toBeNull();
      const tokens = await redeem(request, await choose(browser, stop.page, client, s().atA1Id), flow);
      expect(tokens.refreshToken, 'the switch client answers a refresh token').not.toBeNull();
      const socket = await socketFor(asBearer(tokens.accessToken, 'person at A1 (switch client)'), s().nodeCol);
      const answer = await switchTo(request, client, tokens.refreshToken as string, s().atAId);
      expect(answer.status, JSON.stringify(answer.json)).toBe(200);
      expect(await socket.closeCode('switched away', CLOSE_BOUND_MS)).toBe(4001);
    } finally {
      await browser.dispose();
    }
  });
});
