/**
 * kn-files and kn-mcp below the root (kn-dev/specs/p9/06-async-and-module-surfaces.md R50–R55).
 *
 * The world is slice 03's (support/reach.ts): root → A → {A1, A2}, root → B, a person holding System
 * Administrator at A and A1 and signed in at each. Each case is skipped on a stack that does not
 * serve kn-files, or where kn-mcp is not installed in the tenant.
 */
import { expect, test } from '@playwright/test';

import {
  callTool,
  downloadLink,
  filesServed,
  listAttachments,
  mcpServed,
  show,
  storedAttachment,
  toolNames,
} from '../support/async';
import { admin, call, checkHeadroom, expectStatus, isRecord, resourcesOf } from '../support/org-tree';
import { buildWorld, patchRecord, recordAt, tearDown, toNode, type World } from '../support/reach';
import { issuer, oidcClient, SIGN_IN_WAIT } from '../support/sign-in';
import { forSlice, sliceBuilt } from '../support/slices';

const FILES_WAIT = 'needs kn-files on the stack under test';
const MCP_WAIT = 'needs kn-mcp installed in the tenant, and slice p9/05 (its catalog reads, spec A5)';

test.describe('P9.06 kn-files and kn-mcp at a node', forSlice('p9/06'), () => {
  test.describe.configure({ mode: 'serial' });
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let world: World | undefined;
  let files = false;
  let mcp = false;
  let movedA2 = false;
  const ids: Record<string, string> = {};
  const w = (): World => world as World;

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(240_000);
    await checkHeadroom(request);
    world = await buildWorld(playwright, request, 'fm');
    const { tree, nodeCol } = w();
    for (const [name, node] of [['at-a', tree.a], ['at-a1', tree.a1], ['at-a2', tree.a2], ['at-b', tree.b]] as const) {
      ids[name] = await recordAt(request, nodeCol, name, node);
    }
    files = await filesServed(request, nodeCol, ids['at-a1']);
    mcp = sliceBuilt('p9/05') && (await mcpServed(request));
    if (files) {
      for (const name of ['at-a', 'at-a1', 'at-a2']) {
        ids[`file-${name}`] = await storedAttachment(request, nodeCol, ids[name]);
      }
    }
  });

  test.afterAll(async ({ request }) => {
    await tearDown(request, world);
  });

  test("attachments follow their record's reach", async ({ request }) => {
    // R50, R51: kn-files asks core at the caller's binding. From A1, A1's record's attachments are
    // listed; a sibling's (A2) and an ancestor's (A) are not found, by list and by id. A sees A2's.
    // Once A2's record moves to A1, its attachment follows it with no write of its own
    test.skip(!files, FILES_WAIT);
    const { nodeCol } = w();
    const own = await listAttachments(request, w().atA1, nodeCol, ids['at-a1']);
    expectStatus(own, 200);
    expect(resourcesOf(own).map((row) => row.id)).toEqual([ids['file-at-a1']]);
    for (const name of ['at-a2', 'at-a']) {
      expect((await listAttachments(request, w().atA1, nodeCol, ids[name])).status, `list ${name} from A1`).toBe(404);
      expect((await call(request, w().atA1, 'GET', `/modules/kn-files/attachments/${ids[`file-${name}`]}`)).status, `get ${name}'s from A1`).toBe(404);
    }
    expectStatus(await listAttachments(request, w().atA, nodeCol, ids['at-a2']), 200);
    const moved = await patchRecord(request, admin, nodeCol, ids['at-a2'], {}, toNode(w().tree.a1));
    expect(moved.status, show(moved)).toBe(200);
    movedA2 = true;
    const followed = await listAttachments(request, w().atA1, nodeCol, ids['at-a2']);
    expectStatus(followed, 200);
    expect(resourcesOf(followed).map((row) => row.id)).toEqual([ids['file-at-a2']]);
  });

  test('a download link is refused outside reach', async ({ request }) => {
    // R52: the link is issued only after the parent check at the caller's binding
    test.skip(!files, FILES_WAIT);
    expect((await downloadLink(request, w().atA1, ids['file-at-a'])).status, "an ancestor's attachment from A1").toBe(404);
    const issued = await downloadLink(request, w().atA, ids['file-at-a']);
    // the answer carries a presigned link: its status alone is printed
    expect([200, 201], `download link from A: ${issued.status}`).toContain(issued.status);
  });

  test("kn-mcp's tool list below the root leaves out root-only tools", async ({ request }) => {
    // R54: list_records calls a reach operation; list_config_types, a tool of the admin address
    // (spec p8/41 R15), a root-only one
    test.skip(!mcp, MCP_WAIT);
    const atRoot = await toolNames(request, admin, '/admin');
    expect(atRoot).toEqual(expect.arrayContaining(['list_records', 'list_config_types']));
    const atA1 = await toolNames(request, w().atA1, '/admin');
    expect(atA1).toContain('list_records');
    expect(atA1).not.toContain('list_config_types');
  });

  test('kn-mcp list_records below the root returns only the subtree', async ({ request }) => {
    // R54: every effect goes through the caller-bound delegated token, so core's reach holds
    test.skip(!mcp, MCP_WAIT);
    const answer = await callTool(request, w().atA1, 'list_records', { collection: w().nodeCol.name });
    const document = isRecord(answer) ? answer : {};
    const rows = Array.isArray(document.data) ? (document.data as Record<string, unknown>[]) : [];
    const names = rows.map((row) => (isRecord(row.attributes) ? String(row.attributes.name) : '')).sort();
    // the sibling's (unless the kn-files case moved it to A1), the ancestor's and B's stay out
    expect(names).toContain('at-a1');
    if (!movedA2) expect(names).not.toContain('at-a2');
    expect(names).not.toContain('at-a');
    expect(names).not.toContain('at-b');
  });
});
