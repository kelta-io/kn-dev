/**
 * Slice p9/05's fixture (kn-dev/specs/p9/05-read-surfaces.md): 03's tree and person
 * (./reach.ts), three collections whose `name` is searchable and tracked, a record of each at
 * every node, and a small realtime socket. Not a test file. Self-contained: the suite never
 * imports another suite's runtime, so the socket is a short copy of acceptance/platform's.
 *
 *   root ─┬─ A ─┬─ A1        one record of each collection at root, A, A1, A2 and B
 *         │     └─ A2        (sharedCol, a tenant collection, holds only the root's record)
 *         └─ B
 *
 * Every record's `happenedAt` is the time it was made (metrics need a time field for a comparison).
 * Record names are `<word> <node>`, where `<word>` is one alphanumeric search term unique to
 * the run, so `GET /api/_search?filter[text]=<word>` matches every record of this fixture and
 * nothing else.
 */
import { withCollectionPrefix } from '../../support/wire';
import { expect, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';

import { admin, call, cleanUp, isRecord, resourceOf, resourcesOf, RUN, sleep, type ApiResult, type Client } from './org-tree';
import { ADMIN_PROFILE, buildTree, clientFor, deleteCollection, toNode, type Collection, type Tree } from './reach';
import { assign, newPerson, profileIdOf, retire, type Person } from './sign-in';

export const NODE_NAMES = ['root', 'A', 'A1', 'A2', 'B'] as const;
export type NodeName = (typeof NODE_NAMES)[number];

export interface Surfaces {
  readonly tree: Tree;
  readonly word: string;
  readonly nodeCol: Collection;
  readonly upCol: Collection;
  readonly sharedCol: Collection;
  /** Record ids by collection name, then by node name. */
  readonly records: Record<string, Partial<Record<NodeName, string>>>;
  readonly person: Person;
  readonly atA: Client;
  readonly atA1: Client;
  readonly atAId: string;
  readonly atA1Id: string;
}

export function nodeId(tree: Tree, name: NodeName): string {
  return { root: tree.root, A: tree.a, A1: tree.a1, A2: tree.a2, B: tree.b }[name];
}

async function eventually(what: string, check: () => Promise<boolean>, ms = 30_000): Promise<void> {
  const deadline = Date.now() + ms;
  while (Date.now() < deadline) {
    if (await check()) return;
    await sleep(250);
  }
  throw new Error(`${what}: not within ${ms} ms`);
}

/** Creates a record of `collection` at `node` as the root admin, `happenedAt` now; returns its id. */
export async function recordAt(request: APIRequestContext, collection: Collection, name: string, node: string): Promise<string> {
  const result = await call(request, admin, 'POST', `/api/${collection.name}`, {
    data: { type: collection.name, attributes: { name, happenedAt: new Date().toISOString() }, relationships: toNode(node) },
  });
  expect(result.status, `create ${name} at ${node}: ${JSON.stringify(result.body)}`).toBe(201);
  return resourceOf(result).id;
}

/** A user collection with a searchable, tracked STRING `name`, a DATETIME `happenedAt`, and history on. */
export async function createTrackedCollection(request: APIRequestContext, tag: string, attributes: Record<string, unknown>): Promise<Collection> {
  const name = `acc_p905_${tag}_${RUN}`.replace(/-/g, '_');
  const create = (idPrefix: string) => call(request, admin, 'POST', '/api/collections', {
    data: { type: 'collections', attributes: { name, displayName: `Acc ${name}`, idPrefix, trackHistory: true, ...attributes } },
  });
  const created = typeof attributes.idPrefix === 'string'
    ? await create(attributes.idPrefix)
    : await withCollectionPrefix(name, create);
  expect(created.status, `create collection ${name}: ${JSON.stringify(created.body)}`).toBe(201);
  const id = resourceOf(created).id;
  const field = await call(request, admin, 'POST', '/api/fields', {
    data: {
      type: 'fields',
      attributes: { name: 'name', displayName: 'Name', fieldType: 'STRING', searchable: true, trackHistory: true },
      relationships: { collectionId: { data: { type: 'collections', id } } },
    },
  });
  expect(field.status, JSON.stringify(field.body)).toBe(201);
  const when = await call(request, admin, 'POST', '/api/fields', {
    data: {
      type: 'fields',
      attributes: { name: 'happenedAt', displayName: 'Happened at', fieldType: 'DATETIME' },
      relationships: { collectionId: { data: { type: 'collections', id } } },
    },
  });
  expect(when.status, JSON.stringify(when.body)).toBe(201);
  // A search hit's label is its display field's value (p2/32 C5), the id without one.
  const display = await call(request, admin, 'PATCH', `/api/collections/${id}`, {
    data: { type: 'collections', id, relationships: { displayFieldId: { data: { type: 'fields', id: resourceOf(field).id } } } },
  });
  expect(display.status, JSON.stringify(display.body)).toBe(200);
  await eventually(`record route /api/${name}`, async () => (await call(request, admin, 'GET', `/api/${name}?page[size]=1`)).status === 200);
  return { id, name };
}

export async function buildSurfaces(playwright: PlaywrightWorkerArgs['playwright'], request: APIRequestContext, tag: string): Promise<Surfaces> {
  const tree = await buildTree(request, tag);
  const word = `zq${tag}${RUN}`.replace(/[^a-z0-9]/gi, '');
  const nodeCol = await createTrackedCollection(request, `${tag}_n`, {});
  const upCol = await createTrackedCollection(request, `${tag}_u`, { treeReads: 'down-and-up' });
  const sharedCol = await createTrackedCollection(request, `${tag}_s`, { treeScope: 'tenant' });
  const records: Surfaces['records'] = { [nodeCol.name]: {}, [upCol.name]: {}, [sharedCol.name]: {} };
  for (const collection of [nodeCol, upCol]) {
    for (const node of NODE_NAMES) {
      records[collection.name][node] = await recordAt(request, collection, `${word} ${node}`, nodeId(tree, node));
    }
  }
  records[sharedCol.name].root = await recordAt(request, sharedCol, `${word} root`, tree.root);
  const person = await newPerson(playwright, request, null);
  const profile = await profileIdOf(request, ADMIN_PROFILE);
  const atAId = await assign(request, person.id, tree.a, profile);
  const atA1Id = await assign(request, person.id, tree.a1, profile);
  const atA = await clientFor(playwright, request, person, atAId, 'person at A');
  const atA1 = await clientFor(playwright, request, person, atA1Id, 'person at A1');
  const surfaces = { tree, word, nodeCol, upCol, sharedCol, records, person, atA, atA1, atAId, atA1Id };
  // the indexer is asynchronous (spec p2/32): wait until the root finds every record once
  const all = Object.values(records).flatMap((byNode) => Object.values(byNode));
  await eventually('every fixture record indexed', async () => {
    const hits = await searchIds(request, admin, word);
    return all.every((id) => hits.includes(id as string));
  }, 60_000);
  return surfaces;
}

export async function tearDownSurfaces(request: APIRequestContext, surfaces: Surfaces | undefined): Promise<void> {
  if (surfaces === undefined) return;
  await retire(request, [surfaces.person.id]);
  for (const collection of [surfaces.nodeCol, surfaces.upCol, surfaces.sharedCol]) {
    await deleteCollection(request, collection);
  }
  const { tree } = surfaces;
  await cleanUp(request, admin, [tree.a1, tree.a2, tree.a, tree.b], tree.types);
}

/** The node names whose records of `collection` are among `ids`, sorted. */
export function nodesOf(surfaces: Surfaces, collection: Collection, ids: readonly string[]): NodeName[] {
  const byNode = surfaces.records[collection.name];
  return NODE_NAMES.filter((node) => byNode[node] !== undefined && ids.includes(byNode[node] as string));
}

// ---------------------------------------------------------------------------------------------
// Search, aggregate, metrics, history
// ---------------------------------------------------------------------------------------------

export function search(request: APIRequestContext, client: Client, text: string): Promise<ApiResult> {
  return call(request, client, 'GET', `/api/_search?filter[text]=${encodeURIComponent(text)}&page[size]=100`);
}

/** The record ids a search for `text` returns to `client`; the call must answer 200. */
export async function searchIds(request: APIRequestContext, client: Client, text: string): Promise<string[]> {
  const result = await search(request, client, text);
  expect(result.status, `${client.label} searches: ${JSON.stringify(result.body)}`).toBe(200);
  return resourcesOf(result).map((hit) => hit.id);
}

export function aggregate(request: APIRequestContext, client: Client, collection: Collection, query = ''): Promise<ApiResult> {
  return call(request, client, 'GET', `/api/${collection.name}/_aggregate${query === '' ? '' : `?${query}`}`);
}

/** `total` of an `_aggregate` answer, the count of every row it groups (spec p2/03 → Aggregate contract). */
export async function aggregateCount(request: APIRequestContext, client: Client, collection: Collection, query = ''): Promise<number> {
  const result = await aggregate(request, client, collection, query);
  expect(result.status, `${client.label} aggregates ${collection.name}: ${JSON.stringify(result.body)}`).toBe(200);
  const total = resourceOf(result).attributes.total;
  return typeof total === 'number' ? total : NaN;
}

/** The group keys of one `groupBy` field, sorted. */
export async function groupKeys(request: APIRequestContext, client: Client, collection: Collection, field: string): Promise<string[]> {
  const result = await aggregate(request, client, collection, `groupBy=${field}`);
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const groups = resourceOf(result).attributes.groups;
  return (Array.isArray(groups) ? groups : [])
    .map((group) => (isRecord(group) && isRecord(group.key) ? String(group.key[field]) : ''))
    .sort();
}

/** A range around now that holds every fixture record (`rangeFrom`/`rangeTo` query parameters). */
export function aroundNow(): string {
  const day = 86_400_000;
  const from = new Date(Date.now() - day).toISOString();
  const to = new Date(Date.now() + day).toISOString();
  return `rangeFrom=${encodeURIComponent(from)}&rangeTo=${encodeURIComponent(to)}`;
}

/**
 * Creates a count metric over `collection`, time field `happenedAt`, dimension `name`, with
 * `extra` attributes (a base `filter`, say); returns its name.
 */
export async function createMetric(request: APIRequestContext, collection: Collection, tag: string, extra: Record<string, unknown> = {}): Promise<string> {
  const name = `acc-p905-${tag}-${RUN}`.toLowerCase().replace(/_/g, '-');
  const created = await call(request, admin, 'POST', '/api/metrics', {
    data: {
      type: 'metrics',
      attributes: { name, displayName: `Acc ${name}`, collection: collection.name, measure: { kind: 'count' }, timeField: 'happenedAt', dimensions: [{ field: 'name' }], ...extra },
    },
  });
  expect(created.status, `create metric ${name}: ${JSON.stringify(created.body)}`).toBe(201);
  return name;
}

export async function deleteMetric(request: APIRequestContext, name: string): Promise<void> {
  const found = await call(request, admin, 'GET', `/api/metrics?filter[name]=${encodeURIComponent(name)}`);
  for (const row of found.status === 200 ? resourcesOf(found) : []) {
    await call(request, admin, 'DELETE', `/api/metrics/${row.id}`);
  }
}

/** `total.value` of a metric's results, as a number. */
export async function metricTotal(request: APIRequestContext, client: Client, name: string): Promise<number> {
  const result = await call(request, client, 'GET', `/api/metric-definitions/${name}/results?${aroundNow()}`);
  expect(result.status, `${client.label} reads ${name}: ${JSON.stringify(result.body)}`).toBe(200);
  const total = resourceOf(result).attributes.total;
  return isRecord(total) ? Number(total.value) : NaN;
}

export function history(request: APIRequestContext, client: Client, collection: Collection, id: string, sub = ''): Promise<ApiResult> {
  return call(request, client, 'GET', `/api/${collection.name}/${id}/_history${sub}`);
}

// ---------------------------------------------------------------------------------------------
// The realtime socket (kn-protocol asyncapi/realtime.v1.yaml), copied from acceptance/platform
// ---------------------------------------------------------------------------------------------

export type Message = Record<string, unknown>;

export class Socket {
  private readonly messages: Message[] = [];
  private readonly waiters: (() => void)[] = [];
  readonly closed: Promise<{ code: number; reason: string }>;

  private constructor(private readonly socket: WebSocket) {
    socket.addEventListener('message', (event) => {
      const text = typeof event.data === 'string' ? event.data : Buffer.from(event.data as ArrayBuffer).toString('utf8');
      try {
        const parsed: unknown = JSON.parse(text);
        this.messages.push(isRecord(parsed) ? parsed : { value: parsed });
      } catch {
        this.messages.push({ raw: text });
      }
      this.wake();
    });
    this.closed = new Promise((resolve) =>
      socket.addEventListener('close', (event) => {
        resolve({ code: event.code, reason: event.reason });
        this.wake();
      }),
    );
  }

  private wake(): void {
    for (const wake of this.waiters.splice(0)) wake();
  }

  /** Opens `client`'s socket (`<tenant base>/ws/realtime`, subprotocols `kn.realtime.v1`, `kn.bearer.<token>`). */
  static async open(client: Client): Promise<Socket> {
    const url = `${client.base.replace(/\/$/, '').replace(/^http/, 'ws')}/ws/realtime`;
    const socket = new WebSocket(url, ['kn.realtime.v1', `kn.bearer.${client.token}`]);
    const opened = new Socket(socket);
    await new Promise<void>((resolve, reject) => {
      socket.addEventListener('open', () => resolve(), { once: true });
      void opened.closed.then(({ code }) => reject(new Error(`${client.label}: socket closed before open: ${code}`)));
    });
    return opened;
  }

  static async subscribed(client: Client, ...collections: Collection[]): Promise<Socket> {
    const socket = await Socket.open(client);
    for (const collection of collections) {
      const reply = await socket.subscribeReply(collection.name);
      expect(reply.type, `${client.label} subscribes ${collection.name}: ${JSON.stringify(reply)}`).toBe('subscribed');
    }
    return socket;
  }

  /** The first reply to a subscribe of `collection`: `subscribed` or an error naming it. */
  async subscribeReply(collection: string): Promise<Message> {
    this.socket.send(JSON.stringify({ type: 'subscribe', collection }));
    return this.next(`reply to subscribe ${collection}`, (m) => (m.type === 'subscribed' || m.type === 'error') && m.collection === collection);
  }

  /** The `record.changed` record ids received so far, left on the queue. */
  heard(): string[] {
    return this.messages.filter((m) => m.type === 'record.changed').map((m) => String(m.recordId));
  }

  /** Waits for a `record.changed` of `recordId` (and `changeType`, when given). */
  hear(recordId: string, changeType?: string, timeoutMs = 20_000): Promise<Message> {
    return this.next(
      `record.changed ${recordId}`,
      (m) => m.type === 'record.changed' && m.recordId === recordId && (changeType === undefined || m.changeType === changeType),
      timeoutMs,
    );
  }

  async next(what: string, match: (message: Message) => boolean, timeoutMs = 20_000): Promise<Message> {
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      const index = this.messages.findIndex(match);
      if (index >= 0) return this.messages.splice(index, 1)[0];
      if (this.socket.readyState === WebSocket.CLOSED) {
        const { code, reason } = await this.closed;
        throw new Error(`${what}: the socket closed (${code} ${reason}); seen ${JSON.stringify(this.messages)}`);
      }
      const left = deadline - Date.now();
      if (left <= 0) throw new Error(`${what}: not within ${timeoutMs} ms; seen ${JSON.stringify(this.messages)}`);
      await new Promise<void>((resolve) => {
        const timer = setTimeout(resolve, left);
        this.waiters.push(() => {
          clearTimeout(timer);
          resolve();
        });
      });
    }
  }

  /** The close code, or a rejection after `timeoutMs` while the socket stays open. */
  closeCode(what: string, timeoutMs = 20_000): Promise<number> {
    return Promise.race([
      this.closed.then(({ code }) => code),
      new Promise<number>((_, reject) => setTimeout(() => reject(new Error(`${what}: still open after ${timeoutMs} ms`)), timeoutMs)),
    ]);
  }

  get open(): boolean {
    return this.socket.readyState === WebSocket.OPEN;
  }

  close(): void {
    if (this.socket.readyState === WebSocket.OPEN || this.socket.readyState === WebSocket.CONNECTING) this.socket.close(1000);
  }
}
