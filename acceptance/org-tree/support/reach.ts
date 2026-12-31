/**
 * Slice p9/03's fixture (kn-dev/specs/p9/03-data-plane-enforcement.md): a small tree, three test
 * collections and a person signed in at two of its nodes. Self-contained: the suite never imports
 * another suite's runtime.
 *
 *   root ─┬─ A (reseller) ─┬─ A1 (customer)
 *         │                └─ A2 (customer)
 *         └─ B (reseller)
 *
 * Collections, each with a STRING `name` and a LOOKUP `ref` to itself:
 *   `nodeCol`  treeScope node, treeReads down (the defaults)
 *   `upCol`    treeScope node, treeReads down-and-up
 *   `sharedCol` treeScope tenant
 */
import { expect, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';
import { storedId, withCollectionPrefix } from '../../support/wire';

import {
  admin,
  call,
  cleanUp,
  createNode,
  createShapeTypes,
  isRecord,
  ownRootNodeId,
  resourceOf,
  resourcesOf,
  RUN,
  shapeTypeNames,
  shapeTypes,
  sleep,
  type ApiResult,
  type Client,
  type Resource,
} from './org-tree';
import {
  asBearer,
  assign,
  Browser,
  choose,
  claimsOf,
  newPerson,
  oidcClient,
  pickerOf,
  profileIdOf,
  redeem,
  retire,
  signIn,
  type OidcClient,
  type Person,
} from './sign-in';

/** The profile the person holds at A and A1: it reads and writes every collection (spec §6). */
export const ADMIN_PROFILE = 'System Administrator';

export interface Tree {
  readonly root: string;
  readonly a: string;
  readonly a1: string;
  readonly a2: string;
  readonly b: string;
  readonly types: string[];
}

export interface Collection {
  readonly id: string;
  readonly name: string;
}

export interface World {
  readonly tree: Tree;
  readonly nodeCol: Collection;
  readonly upCol: Collection;
  readonly sharedCol: Collection;
  readonly person: Person;
  /** The person bound at A, and at A1. */
  readonly atA: Client;
  readonly atA1: Client;
}

export async function buildTree(request: APIRequestContext, tag: string): Promise<Tree> {
  const shape = shapeTypes(tag);
  await createShapeTypes(request, admin, shape);
  const root = await ownRootNodeId(request, admin);
  const a = await createNode(request, admin, `A ${tag} ${RUN}`, shape.reseller, root);
  const a1 = await createNode(request, admin, `A1 ${tag} ${RUN}`, shape.customer, a);
  const a2 = await createNode(request, admin, `A2 ${tag} ${RUN}`, shape.customer, a);
  const b = await createNode(request, admin, `B ${tag} ${RUN}`, shape.reseller, root);
  return { root, a, a1, a2, b, types: shapeTypeNames(shape) };
}

async function eventually(what: string, check: () => Promise<boolean>): Promise<void> {
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    if (await check()) return;
    await sleep(250);
  }
  throw new Error(`${what}: not ready after 30 s`);
}

/** Creates a user collection with `name` (STRING) and `ref` (LOOKUP to itself). */
export async function createCollection(request: APIRequestContext, tag: string, attributes: Record<string, unknown>): Promise<Collection> {
  const name = `acc_p903_${tag}_${RUN}`.replace(/-/g, '_');
  const create = (idPrefix: string) => call(request, admin, 'POST', '/api/collections', {
    data: { type: 'collections', attributes: { name, displayName: `Acc ${name}`, idPrefix, ...attributes } },
  });
  const created = typeof attributes.idPrefix === 'string'
    ? await create(attributes.idPrefix)
    : await withCollectionPrefix(name, create);
  expect(created.status, `create collection ${name}: ${JSON.stringify(created.body)}`).toBe(201);
  const id = resourceOf(created).id;
  const field = (attrs: Record<string, unknown>, relationships: Record<string, unknown> = {}) =>
    call(request, admin, 'POST', '/api/fields', {
      data: {
        type: 'fields',
        attributes: { displayName: attrs.name, ...attrs },
        relationships: { collectionId: { data: { type: 'collections', id } }, ...relationships },
      },
    });
  const text = await field({ name: 'name', fieldType: 'STRING' });
  expect(text.status, JSON.stringify(text.body)).toBe(201);
  const ref = await field({ name: 'ref', fieldType: 'LOOKUP' }, { referenceCollectionId: { data: { type: 'collections', id } } });
  expect(ref.status, JSON.stringify(ref.body)).toBe(201);
  await eventually(`record route /api/${name}`, async () => (await call(request, admin, 'GET', `/api/${name}?page[size]=1`)).status === 200);
  return { id, name };
}

export async function deleteCollection(request: APIRequestContext, collection: Collection): Promise<void> {
  const result = await call(request, admin, 'DELETE', `/api/collections/${collection.id}?confirmDestructive=true`);
  expect([204, 404], `clean up collection ${collection.name}: ${JSON.stringify(result.body)}`).toContain(result.status);
}

/** Signs `person` in with `prompt=select_account` and picks `assignmentId`; returns a bearer client. */
export async function clientFor(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  person: Person,
  assignmentId: string,
  label: string,
): Promise<Client> {
  const browser = await Browser.open(playwright);
  try {
    const { stop, flow } = await signIn(browser, oidcClient as OidcClient, person, { prompt: 'select_account' });
    expect(pickerOf(stop.page), 'prompt=select_account shows the picker').not.toBeNull();
    // The picker and the claim hold the stored UUID, not the API's wire id (spec p10/09 R40, C8).
    const stored = storedId(assignmentId.slice(0, 3), assignmentId);
    const done = await choose(browser, stop.page, oidcClient as OidcClient, stored);
    const token = (await redeem(request, done, flow)).accessToken;
    expect(claimsOf(token).org_assignment, 'bound where the case expects').toBe(stored);
    return asBearer(token, label);
  } finally {
    await browser.dispose();
  }
}

export async function buildWorld(playwright: PlaywrightWorkerArgs['playwright'], request: APIRequestContext, tag: string): Promise<World> {
  const tree = await buildTree(request, tag);
  const nodeCol = await createCollection(request, `${tag}_n`, {});
  const upCol = await createCollection(request, `${tag}_u`, { treeReads: 'down-and-up' });
  const sharedCol = await createCollection(request, `${tag}_s`, { treeScope: 'tenant' });
  const person = await newPerson(playwright, request, null);
  const profile = await profileIdOf(request, ADMIN_PROFILE);
  const atAId = await assign(request, person.id, tree.a, profile);
  const atA1Id = await assign(request, person.id, tree.a1, profile);
  const atA = await clientFor(playwright, request, person, atAId, 'person at A');
  const atA1 = await clientFor(playwright, request, person, atA1Id, 'person at A1');
  return { tree, nodeCol, upCol, sharedCol, person, atA, atA1 };
}

export async function tearDown(request: APIRequestContext, world: World | undefined): Promise<void> {
  if (world === undefined) return;
  await retire(request, [world.person.id]);
  for (const collection of [world.nodeCol, world.upCol, world.sharedCol]) {
    await deleteCollection(request, collection);
  }
  const { tree } = world;
  await cleanUp(request, admin, [tree.a1, tree.a2, tree.a, tree.b], tree.types);
}

// ---------------------------------------------------------------------------------------------
// Records
// ---------------------------------------------------------------------------------------------

export function toNode(node: string): Record<string, unknown> {
  return { orgNode: { data: { type: 'org-nodes', id: node } } };
}

export function toRecord(collection: Collection, id: string): Record<string, unknown> {
  return { ref: { data: { type: collection.name, id } } };
}

export function postRecord(
  request: APIRequestContext,
  client: Client,
  collection: Collection,
  name: string,
  relationships?: Record<string, unknown>,
): Promise<ApiResult> {
  const data: Record<string, unknown> = { type: collection.name, attributes: { name } };
  if (relationships !== undefined) data.relationships = relationships;
  return call(request, client, 'POST', `/api/${collection.name}`, { data });
}

/** Creates a record as tenant A's admin (a root binding) at `node`; returns its id. */
export async function recordAt(request: APIRequestContext, collection: Collection, name: string, node: string): Promise<string> {
  const result = await postRecord(request, admin, collection, name, toNode(node));
  expect(result.status, `create ${name} at ${node}: ${JSON.stringify(result.body)}`).toBe(201);
  return resourceOf(result).id;
}

export function patchRecord(
  request: APIRequestContext,
  client: Client,
  collection: Collection,
  id: string,
  attributes: Record<string, unknown>,
  relationships?: Record<string, unknown>,
): Promise<ApiResult> {
  const data: Record<string, unknown> = { type: collection.name, id, attributes };
  if (relationships !== undefined) data.relationships = relationships;
  return call(request, client, 'PATCH', `/api/${collection.name}/${id}`, { data });
}

/** The record names a client lists in `collection` (one page of 200). */
export async function namesSeen(request: APIRequestContext, client: Client, collection: Collection, query = ''): Promise<string[]> {
  const result = await call(request, client, 'GET', `/api/${collection.name}?page[size]=200${query}`);
  expect(result.status, `${client.label} lists ${collection.name}: ${JSON.stringify(result.body)}`).toBe(200);
  return resourcesOf(result).map((row) => String(row.attributes.name)).sort();
}

/** The list's `meta.page.total` (spec p2/40 D5); -1 when it has none. */
export async function countSeen(request: APIRequestContext, client: Client, collection: Collection): Promise<number> {
  const result = await call(request, client, 'GET', `/api/${collection.name}?page[size]=1`);
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const meta = isRecord(result.body.meta) ? result.body.meta : {};
  const page = isRecord(meta.page) ? meta.page : {};
  return typeof page.total === 'number' ? page.total : -1;
}

export function nodeOf(resource: Resource): string | null {
  const data = resource.relationships?.orgNode?.data;
  return data === undefined || data === null ? null : data.id;
}
