/**
 * P9.14 — the gate's isolation matrix (spec: kn-dev/specs/p9/14-gate.md → R11–R22). Kelta Next
 * suite, black-box. Seven vantages of the gate tree (support/gate-tree.ts) read every surface, and
 * each is served exactly its subtree: the expectation is computed from the tree's parent map and
 * its live map (R13), never written by hand.
 *
 * Environment: support/org-tree.ts and support/sign-in.ts (OIDC_* through the gate token client),
 * kn-files served to tenant A, kn-mcp installed in tenant A. QUIET_MS (default 5000): how long the
 * realtime case listens after the last expected message for one it must not get.
 *
 * Serial, in C9's order: the move (R15) and the approvals (R18) last, so each case starts from
 * the state the live map says.
 */
import { test, expect, type APIRequestContext } from '@playwright/test';

import { admin, call, checkHeadroom, expectError, expectStatus, isRecord, resourceOf, resourcesOf, sleep, type Client } from '../support/org-tree';
import {
  auditEvents,
  ANCESTOR_READ,
  callTool,
  createFlow,
  createProcess,
  csvFile,
  deleteFlow,
  deleteProcess,
  downloadLink,
  filesServed,
  launched,
  listAttachments,
  mcp,
  mcpServed,
  poll,
  postBulk,
  relatedId,
  storedAttachment,
  submit,
} from '../support/async';
import { aggregate, aggregateCount, createMetric, deleteMetric, history, metricTotal, searchIds, Socket } from '../support/surfaces';
import { dropValues, effectiveAt, fromNode, setNodeValue } from '../support/branding';
import { readUsage } from '../support/node-quotas';
import { issuer, newPerson, oidcClient, retire, SIGN_IN_WAIT } from '../support/sign-in';
import { forSlice } from '../support/slices';
import {
  allOf,
  buildGateTree,
  childrenOf,
  expectedFor,
  gateIdsSeen,
  inReach,
  MARKED_KEY,
  moveGateRecord,
  NODE_ADMIN_PERMISSIONS,
  outsideOf,
  PARENT,
  place,
  reachOf,
  SYSTEM_ADMINISTRATOR,
  relatedOf,
  tearDownGate,
  VANTAGES,
  type GateTree,
  type Vantage,
} from '../support/gate-tree';

const QUIET_MS = Number(process.env.QUIET_MS ?? '5000');
const DOCUMENTS = '/api/documents';

function show(result: { status: number; body: unknown }): string {
  return `${result.status} ${JSON.stringify(result.body)}`;
}

test.describe('P9.14 gate matrix', forSlice('p9/14'), () => {
  test.describe.configure({ mode: 'serial', timeout: 900_000 });
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let tree: GateTree | undefined;
  const t = (): GateTree => tree as GateTree;
  const c = (v: Vantage): Client => t().clients[v];
  const metrics: string[] = [];
  const flows: string[] = [];
  const processes: string[] = [];
  const values: string[] = [];
  const templates: string[] = [];
  const requests: string[] = [];
  const retired: string[] = [];

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(900_000);
    await checkHeadroom(request);
    tree = await buildGateTree(playwright, request, 'matrix', { nodeAdmin: true });
    // the indexer is asynchronous (p2/32): wait until the root finds every record once
    const all = allOf(t(), 'gateCol');
    const found = await poll(() => searchIds(request, admin, t().word), (ids) => all.every((id) => ids.includes(id)), 60_000);
    expect(all.filter((id) => !found.includes(id)), 'every gate record is indexed').toEqual([]);
  });

  test.afterAll(async ({ request }) => {
    test.setTimeout(600_000);
    for (const id of requests) {
      await call(request, admin, 'PATCH', `/api/approval-requests/${id}`, { data: { type: 'approval-requests', id, attributes: { status: 'RECALLED' } } });
    }
    for (const id of processes) await deleteProcess(request, id);
    for (const id of flows) await deleteFlow(request, id);
    for (const name of metrics) await deleteMetric(request, name);
    for (const id of templates) await call(request, admin, 'DELETE', `/api/document-templates/${id}`);
    await dropValues(request, values);
    await retire(request, retired);
    await tearDownGate(request, tree);
  });

  test('the gate tree is built as the README draws it', async ({ request }) => {
    // R11: seven nodes of three types of the run, each under its parent
    const typeOf: Record<Vantage, string | null> = {
      root: null,
      A: t().types.reseller,
      B: t().types.reseller,
      A1: t().types.customer,
      A2: t().types.customer,
      B1: t().types.customer,
      'A2-dept': t().types.department,
    };
    for (const v of VANTAGES) {
      const read = await call(request, admin, 'GET', `/api/org-nodes/${t().nodes[v]}`);
      expectStatus(read, 200);
      const node = resourceOf(read);
      const parent = PARENT[v];
      expect(relatedOf(node, 'parent'), `${v}'s parent`).toBe(parent === null ? null : t().nodes[parent]);
      if (typeOf[v] !== null) expect(node.attributes.nodeType, `${v}'s type`).toBe(typeOf[v]);
    }
    // R12: each vantage carries its node; /api/me names it
    for (const v of VANTAGES) {
      const me = await call(request, c(v), 'GET', '/api/me');
      expectStatus(me, 200);
      expect(relatedOf(me.body.data, 'orgNode'), `${v}'s binding`).toBe(t().nodes[v]);
    }
    const nodeAdmin = t().nodeAdmin;
    expect(nodeAdmin, 'nodeAdminA was built').not.toBeNull();
    const me = await call(request, nodeAdmin!.client, 'GET', '/api/me');
    expect(relatedOf(me.body.data, 'orgNode'), "nodeAdminA's binding").toBe(t().nodes.A);
    // nodeAdminA's profile holds R12's permissions
    const held: string[] = [];
    for (const grant of t().made.grants) {
      const read = await call(request, admin, 'GET', `/api/profile-system-permissions/${grant}`);
      if (read.status === 200 && relatedOf(read.body.data, 'profileId') === nodeAdmin!.profile.id) held.push(String(resourceOf(read).attributes.permissionName));
    }
    expect(held.sort()).toEqual([...NODE_ADMIN_PERMISSIONS].sort());
  });

  test('records: each vantage reads exactly its subtree', async ({ request }) => {
    // R14
    const all = allOf(t(), 'gateCol');
    for (const v of VANTAGES) {
      expect(await gateIdsSeen(request, t(), c(v)), `${v} lists its subtree`).toEqual(expectedFor(t(), 'gateCol', v));
      for (const id of all) {
        const read = await call(request, c(v), 'GET', `/api/${t().gateCol.name}/${id}`);
        if (expectedFor(t(), 'gateCol', v).includes(id)) expect(read.status, `${v} gets ${id}`).toBe(200);
        else expectError(read, 404, 'NOT_FOUND');
      }
      for (const id of outsideOf(t(), 'gateCol', v)) {
        const before = resourceOf(await call(request, admin, 'GET', `/api/${t().gateCol.name}/${id}`));
        expectError(
          await call(request, c(v), 'PATCH', `/api/${t().gateCol.name}/${id}`, { data: { type: t().gateCol.name, id, attributes: { name: 'nope' } } }),
          404,
          'NOT_FOUND',
        );
        expectError(await call(request, c(v), 'DELETE', `/api/${t().gateCol.name}/${id}`), 404, 'NOT_FOUND');
        const after = resourceOf(await call(request, admin, 'GET', `/api/${t().gateCol.name}/${id}`));
        expect(after.attributes.name, `${id} is unchanged`).toBe(before.attributes.name);
        expect(relatedOf(after, 'orgNode')).toBe(relatedOf(before, 'orgNode'));
      }
    }
  });

  test('aggregate, metrics, search and history: each vantage counts and finds exactly its subtree', async ({ request }) => {
    // R16
    const metric = await createMetric(request, t().gateCol, 'g14');
    metrics.push(metric);
    const placed = t().placed.get('gateCol') ?? new Map<string, Vantage>();
    const countAt = (n: Vantage): number => [...placed.values()].filter((node) => node === n).length;
    for (const v of VANTAGES) {
      const expected = expectedFor(t(), 'gateCol', v);
      expect(await aggregateCount(request, c(v), t().gateCol), `${v}'s _aggregate total`).toBe(expected.length);
      for (const n of VANTAGES) {
        const result = await aggregate(request, c(v), t().gateCol, `filter[orgNode][eq]=${t().nodes[n]}`);
        expect(result.status, `${v} counts at ${n}: ${show(result)}`).toBe(200);
        expect(resourceOf(result).attributes.total, `${v} counts at ${n}`).toBe(inReach(v, n) ? countAt(n) : 0);
      }
      const total = await poll(() => metricTotal(request, c(v), metric), (value) => value === expected.length, 15_000);
      expect(total, `${v}'s metric total`).toBe(expected.length);
      const hits = (await searchIds(request, c(v), t().word)).filter((id) => placed.has(id)).sort();
      expect(hits, `${v}'s search`).toEqual(expected);
      for (const id of allOf(t(), 'gateCol')) {
        const read = await history(request, c(v), t().gateCol, id);
        if (expected.includes(id)) expect(read.status, `${v} reads ${id}'s history: ${show(read)}`).toBe(200);
        else expectError(read, 404, 'NOT_FOUND');
      }
    }
  });

  test('realtime: seven sockets each hear exactly their subtree', async ({ request }) => {
    // R17
    const sockets = new Map<Vantage, Socket>();
    try {
      for (const v of VANTAGES) sockets.set(v, await Socket.subscribed(c(v), t().gateCol));
      for (const v of VANTAGES) {
        const id = t().records[v];
        const updated = await call(request, admin, 'PATCH', `/api/${t().gateCol.name}/${id}`, {
          data: { type: t().gateCol.name, id, attributes: { name: `${t().word} ${v} heard` } },
        });
        expect(updated.status, show(updated)).toBe(200);
      }
      const ours = new Set(Object.values(t().records));
      for (const v of VANTAGES) {
        const socket = sockets.get(v) as Socket;
        const expected = reachOf(v).map((n) => t().records[n]);
        for (const id of expected) await socket.hear(id, undefined, 30_000);
      }
      await sleep(QUIET_MS);
      for (const v of VANTAGES) {
        const extra = (sockets.get(v) as Socket).heard().filter((id) => ours.has(id) && !reachOf(v).some((n) => t().records[n] === id));
        expect(extra, `${v} heard nothing outside its subtree`).toEqual([]);
      }
    } finally {
      for (const socket of sockets.values()) socket.close();
    }
  });

  test("attachments and documents: each vantage reaches exactly its subtree's", async ({ request }) => {
    // R19: one attachment (kn-files) and one document per record, both at the record's node
    expect(await filesServed(request, t().gateCol, t().records.root), 'kn-files serves tenant A').toBe(true);
    const template = await call(request, admin, 'POST', '/api/document-templates', {
      data: {
        type: 'document-templates',
        attributes: {
          key: `acc-p914-${t().tag}-${t().word}`.slice(0, 60),
          label: 'P9.14 gate document',
          collection: t().gateCol.name,
          active: true,
          body: [{ type: 'paragraph', content: [{ type: 'field', path: 'name' }] }],
        },
      },
    });
    expect(template.status, show(template)).toBe(201);
    templates.push(resourceOf(template).id);
    const key = String(resourceOf(template).attributes.key);
    const attachmentOf = new Map<string, string>();
    const documentOf = new Map<string, string>();
    for (const [record, node] of t().placed.get('gateCol') ?? []) {
      const attachment = await storedAttachment(request, t().gateCol, record);
      attachmentOf.set(record, attachment);
      place(t(), 'attachment', attachment, node);
      const document = await call(request, admin, 'POST', DOCUMENTS, {
        data: { type: 'documents', attributes: { template: key, collection: t().gateCol.name, record } },
      });
      expect(document.status, show(document)).toBe(201);
      documentOf.set(record, resourceOf(document).id);
      place(t(), 'document', resourceOf(document).id, node);
    }
    for (const v of VANTAGES) {
      for (const [record, node] of t().placed.get('gateCol') ?? []) {
        const attachments = await listAttachments(request, c(v), t().gateCol, record);
        const documents = await call(request, c(v), 'GET', `${DOCUMENTS}?filter[collection]=${t().gateCol.name}&filter[record]=${record}`);
        const attachment = attachmentOf.get(record) as string;
        const document = documentOf.get(record) as string;
        if (inReach(v, node)) {
          expectStatus(attachments, 200);
          expect(resourcesOf(attachments).map((row) => row.id), `${v} lists ${node}'s attachment`).toEqual([attachment]);
          expectStatus(documents, 200);
          expect(resourcesOf(documents).map((row) => row.id), `${v} lists ${node}'s document`).toEqual([document]);
          expectStatus(await call(request, c(v), 'GET', `${DOCUMENTS}/${document}`), 200);
        } else {
          expect(attachments.status, `${v} lists ${node}'s attachments`).toBe(404);
          if (documents.status === 200) expect(resourcesOf(documents), `${v} lists no document at ${node}`).toEqual([]);
          else expect(documents.status, `${v} lists ${node}'s documents: ${show(documents)}`).toBe(404);
          expect((await call(request, c(v), 'GET', `/modules/kn-files/attachments/${attachment}`)).status, `${v} gets ${node}'s attachment`).toBe(404);
          expect((await downloadLink(request, c(v), attachment)).status, `${v}'s download link at ${node}`).toBe(404);
          expectError(await call(request, c(v), 'GET', `${DOCUMENTS}/${document}`), 404, 'NOT_FOUND');
        }
      }
    }
  });

  test('kn-mcp: list_records and get_record answer exactly the subtree', async ({ request }) => {
    // R20
    expect(await mcpServed(request), 'kn-mcp is installed in tenant A').toBe(true);
    for (const v of VANTAGES.filter((n) => n !== 'root')) {
      const answer = await callTool(request, c(v), 'list_records', { collection: t().gateCol.name, page: { size: 200 } });
      const document = isRecord(answer) ? answer : {};
      const rows = Array.isArray(document.data) ? (document.data as Record<string, unknown>[]) : [];
      const known = new Set(allOf(t(), 'gateCol'));
      const ids = rows.map((row) => String(row.id)).filter((id) => known.has(id)).sort();
      expect(ids, `${v}'s list_records`).toEqual(expectedFor(t(), 'gateCol', v));
      for (const id of outsideOf(t(), 'gateCol', v)) {
        const message = await mcp(request, c(v), 'tools/call', { name: 'get_record', arguments: { collection: t().gateCol.name, id } });
        const result = isRecord(message.result) ? message.result : {};
        expect(message.error !== undefined || result.isError === true, `${v}'s get_record of ${id} is not found: ${JSON.stringify(message)}`).toBe(true);
        expect(JSON.stringify(message), `${v}'s get_record of ${id} names no row`).not.toContain(`"name":"${t().word}`);
      }
    }
  });

  test("audit: nodes are refused the log, and the root sees A's ancestor reads only", async ({ request }) => {
    // R21
    for (const v of VANTAGES.filter((n) => n !== 'root')) {
      expectError(await call(request, c(v), 'GET', '/api/audit-events?page[size]=1'), 403, 'ORG_NODE_NOT_ENFORCED');
    }
    const since = new Date(Date.now() - 1000).toISOString();
    await gateIdsSeen(request, t(), c('A'));
    await gateIdsSeen(request, t(), c('A2-dept'));
    const pA = t().people.pA.id;
    const pDept = t().people.pDept.id;
    const mine = (actor: string) => (events: Awaited<ReturnType<typeof auditEvents>>) =>
      events.filter((event) => relatedId(event, 'actor') === actor && isRecord(event.attributes.details) && event.attributes.details.collection === t().gateCol.name);
    const fromA = await poll(() => auditEvents(request, ANCESTOR_READ, since), (events) => mine(pA)(events).length > 0, 15_000);
    const aEvents = mine(pA)(fromA);
    expect(aEvents.length, "one ancestor read for pA's read").toBe(1);
    expect(relatedId(aEvents[0], 'actorOrgNode'), 'the event names the reader node').toBe(t().nodes.A);
    const details = aEvents[0].attributes.details as Record<string, unknown>;
    expect([...(details.nodes as string[])].sort()).toEqual(strictlyBelowIds('A'));
    await sleep(QUIET_MS);
    expect(mine(pDept)(await auditEvents(request, ANCESTOR_READ, since)), "pDept's read of its own node is not audited").toEqual([]);
  });

  function strictlyBelowIds(v: Vantage): string[] {
    const placed = t().placed.get('gateCol') ?? new Map<string, Vantage>();
    const nodes = new Set([...placed.values()].filter((n) => inReach(v, n) && n !== v));
    return [...nodes].map((n) => t().nodes[n]).sort();
  }

  test('directory: a person at A1 and B1 shows at A with A1 only', async ({ request }) => {
    // R22, 07 R16, R17
    const nodeAdmin = t().nodeAdmin!;
    const people = t().people;
    const ours = new Set([...Object.values(people).map((p) => p.id), nodeAdmin.person.id]);
    const listed = await call(request, nodeAdmin.client, 'GET', '/api/users?page[size]=200');
    expectStatus(listed, 200);
    const seen = resourcesOf(listed).map((row) => row.id).filter((id) => ours.has(id)).sort();
    expect(seen).toEqual([people.pA.id, people.pA2.id, people.pDept.id, people.pDual.id, nodeAdmin.person.id].sort());
    expectError(await call(request, nodeAdmin.client, 'GET', `/api/users/${people.pB.id}`), 404, 'NOT_FOUND');
    const dual = await call(request, nodeAdmin.client, 'GET', `/api/users/${people.pDual.id}`);
    expectStatus(dual, 200);
    const b1Assignment = t().assignments.get('pDual@B1') as string;
    expect(JSON.stringify(dual.body), "pDual's row names nothing of B1").not.toContain(t().nodes.B1);
    expect(JSON.stringify(dual.body)).not.toContain(b1Assignment);
    const assignments = await call(request, nodeAdmin.client, 'GET', `/api/org-assignments?filter[user][eq]=${people.pDual.id}&page[size]=200`);
    expectStatus(assignments, 200);
    expect(resourcesOf(assignments).map((row) => row.id)).toEqual([t().assignments.get('pDual@A1')]);
    expectError(await call(request, nodeAdmin.client, 'GET', `/api/org-assignments/${b1Assignment}`), 404, 'NOT_FOUND');
  });

  test('usage answers exactly the nodes in reach', async ({ request }) => {
    // R22, 11 R23–R25
    for (const v of VANTAGES) {
      for (const n of VANTAGES) {
        const read = await readUsage(request, c(v), `?filter[orgNode][eq]=${t().nodes[n]}`);
        if (inReach(v, n)) {
          expect(read.status, `${v} reads ${n}'s usage: ${show(read)}`).toBe(200);
          expect(resourcesOf(read).map((row) => row.id)).toEqual([t().nodes[n]]);
        } else {
          expectError(read, 404, 'NOT_FOUND');
        }
      }
      const children = await readUsage(request, c(v), `?filter[parent][eq]=${t().nodes[v]}`);
      expect(children.status, `${v} lists its children's usage: ${show(children)}`).toBe(200);
      const tree = new Set(Object.values(t().nodes));
      expect(
        resourcesOf(children)
          .map((row) => row.id)
          .filter((id) => tree.has(id))
          .sort(),
        `${v}'s children`,
      ).toEqual(childrenOf(v).map((n) => t().nodes[n]).sort());
    }
  });

  test("settings: A's value reaches A's subtree only", async ({ request }) => {
    // R22, 08 R1–R6
    const brand = `Gate brand ${t().word}`;
    values.push(await setNodeValue(request, MARKED_KEY, t().nodes.A, brand));
    for (const n of VANTAGES) {
      const expectA = inReach('A', n);
      const effective = await effectiveAt(request, MARKED_KEY, t().nodes[n], (e) => fromNode(e, t().nodes.A) === expectA);
      expect(fromNode(effective, t().nodes.A), `A's value at ${n}`).toBe(expectA);
      if (expectA) expect(effective.value).toBe(brand);
    }
  });

  test('include: a reference moved out of reach is left out', async ({ request }) => {
    // R15, 03 R21, R23
    const col = t().gateCol.name;
    const a2 = t().records.A2;
    const dept = t().records['A2-dept'];
    const linked = await call(request, admin, 'PATCH', `/api/${col}/${a2}`, {
      data: { type: col, id: a2, attributes: {}, relationships: { ref: { data: { type: col, id: dept } } } },
    });
    expect(linked.status, show(linked)).toBe(200);
    await moveGateRecord(request, t(), dept, 'B1');
    const fromA2 = await call(request, c('A2'), 'GET', `/api/${col}?include=ref&page[size]=200`);
    expectStatus(fromA2, 200);
    const row = resourcesOf(fromA2).find((r) => r.id === a2);
    expect(row, "A2's record is listed").toBeDefined();
    expect(relatedOf(row, 'ref'), 'the reference keeps its id').toBe(dept);
    const included = Array.isArray(fromA2.body.included) ? (fromA2.body.included as Record<string, unknown>[]) : [];
    expect(included.map((r) => r.id), 'the moved record is not included').not.toContain(dept);
    expectError(await call(request, c('A2'), 'GET', `/api/${col}/${dept}`), 404, 'NOT_FOUND');
    expectStatus(await call(request, c('B1'), 'GET', `/api/${col}/${dept}`), 200);
    expectError(await call(request, c('B1'), 'GET', `/api/${col}/${a2}`), 404, 'NOT_FOUND');
    expect(await gateIdsSeen(request, t(), c('B1'))).toEqual(expectedFor(t(), 'gateCol', 'B1'));
    expect(await gateIdsSeen(request, t(), c('A2'))).toEqual(expectedFor(t(), 'gateCol', 'A2'));
  });

  test('work: runs, bulk jobs and approval requests are listed in reach', async ({ playwright, request }) => {
    // R18
    const flow = await createFlow(request, { definition: { startAt: 'Done', states: { Done: { type: 'succeed' } } } });
    flows.push(flow.id);
    for (const v of VANTAGES.filter((n) => n !== 'root')) {
      place(t(), 'run', await launched(request, c(v), flow.id), v);
      const job = await postBulk(request, c(v), { operation: 'insert', collection: t().workCol.name, file: csvFile(`name\nwork ${v}\n`) });
      expect(job.status, `${v}'s bulk job: ${show(job)}`).toBe(201);
      place(t(), 'bulk', resourceOf(job).id, v);
    }
    // An approver at the root reaches every record (06 R28: one bound below the root is unavailable
    // for a record outside its subtree); it reads gateCol, and is not the submitter (the root's admin)
    const approver = await newPerson(playwright, request, SYSTEM_ADMINISTRATOR);
    retired.push(approver.id);
    processes.push(await createProcess(request, t().gateCol, approver.email));
    for (const [record, node] of t().placed.get('gateCol') ?? []) {
      const pending = await submit(request, t().gateCol, record);
      requests.push(pending.id);
      place(t(), 'approval', pending.id, node);
    }
    for (const v of VANTAGES) {
      const runs = (await listIds(request, c(v), `/api/flow-runs?filter[flow]=${flow.id}`)).sort();
      expect(runs, `${v}'s runs`).toEqual(expectedFor(t(), 'run', v));
      const knownBulk = new Set(allOf(t(), 'bulk'));
      expect((await listIds(request, c(v), '/api/bulk-jobs')).filter((id) => knownBulk.has(id)).sort(), `${v}'s bulk jobs`).toEqual(expectedFor(t(), 'bulk', v));
      const knownRequests = new Set(allOf(t(), 'approval'));
      expect(
        (await listIds(request, c(v), '/api/approval-requests')).filter((id) => knownRequests.has(id)).sort(),
        `${v}'s approval requests`,
      ).toEqual(expectedFor(t(), 'approval', v));
      for (const [kind, path] of [['run', 'flow-runs'], ['bulk', 'bulk-jobs'], ['approval', 'approval-requests']] as const) {
        for (const id of outsideOf(t(), kind, v)) {
          expectError(await call(request, c(v), 'GET', `/api/${path}/${id}`), 404, 'NOT_FOUND');
        }
      }
    }
  });
});

async function listIds(request: APIRequestContext, client: Client, path: string): Promise<string[]> {
  const separator = path.includes('?') ? '&' : '?';
  const result = await call(request, client, 'GET', `${path}${separator}page[size]=200`);
  expect(result.status, `${client.label} lists ${path}: ${show(result)}`).toBe(200);
  return resourcesOf(result).map((row) => row.id);
}

