/**
 * P9.14 — the gate tree (kn-dev/specs/p9/14-gate.md R11–R13): the README's fixture tree, its
 * collections, its people and the live map every gate expectation reads. Not a test file.
 * Self-contained: the suite never imports another suite's runtime.
 *
 *   root ─┬─ A (reseller) ─┬─ A1 (customer)
 *         │                └─ A2 (customer) ── A2-dept (department)
 *         └─ B (reseller) ─── B1 (customer)
 *
 * Node types of the run: `gate-reseller-<run>` under the root type, `gate-customer-<run>` under
 * it, `gate-department-<run>` under that. Collections, both `treeScope: node`, `treeReads: down`:
 * `gateCol` (a searchable, tracked STRING `name`, a DATETIME `happenedAt` for metrics, a LOOKUP
 * `ref` to itself, a system-maintained `stage` an approval writes) with one record at each of the
 * seven nodes, and `workCol` (a STRING `name`) that bulk jobs write.
 *
 * People (R12), each a tenant A user of the run, signed in through OIDC_CLIENT_ID (the gate token
 * client, 7200 s tokens): `pA` at A, `pA2` at A2, `pDept` at A2-dept, `pB` at B, each holding
 * System Administrator there, and `pDual` holding System Administrator at A1 and at B1. The seven
 * vantages are root (ADMIN_TOKEN), A, A1 (`pDual` at A1), A2, A2-dept, B and B1 (`pDual` at B1).
 * With `nodeAdmin`, `nodeAdminA` holds the run's node-admin profile at A, whose ceiling names only
 * the run's reader profile (read on `gateCol`).
 *
 * Expected visibility is never written by hand (R13): `reachOf(v)` is v's subtree computed from
 * the parent map, and the objects at a node come from the live map (`placed`), which records
 * every object a case creates or moves.
 */
import { withCollectionPrefix } from '../../support/wire';
import { expect, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';

import { admin, call, cleanUp, createNode, createType, isRecord, ownRootNodeId, resourceOf, resourcesOf, ROOT_TYPE, RUN, sleep, type Client } from './org-tree';
import { createTrackedCollection } from './surfaces';
import { deleteCollection, toNode, type Collection } from './reach';
import { addStageField } from './async';
import {
  asBearer,
  assign,
  Browser,
  choose,
  claimId,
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

export const VANTAGES = ['root', 'A', 'A1', 'A2', 'A2-dept', 'B', 'B1'] as const;
export type Vantage = (typeof VANTAGES)[number];

/** The README's parent map: every node but the root has one parent. */
export const PARENT: Readonly<Record<Vantage, Vantage | null>> = {
  root: null,
  A: 'root',
  A1: 'A',
  A2: 'A',
  'A2-dept': 'A2',
  B: 'root',
  B1: 'B',
};

export const SYSTEM_ADMINISTRATOR = 'System Administrator';

/** The nodes of v's subtree, v included, in VANTAGES order (R13). */
export function reachOf(v: Vantage, parent: Readonly<Record<Vantage, Vantage | null>> = PARENT): Vantage[] {
  const inside = (node: Vantage): boolean => {
    for (let at: Vantage | null = node; at !== null; at = parent[at]) {
      if (at === v) return true;
    }
    return false;
  };
  return VANTAGES.filter(inside);
}

/** Whether `node` is in v's subtree. */
export function inReach(v: Vantage, node: Vantage): boolean {
  return reachOf(v).includes(node);
}

/** The nodes strictly below v. */
export function strictlyBelow(v: Vantage): Vantage[] {
  return reachOf(v).filter((node) => node !== v);
}

/** The children of v. */
export function childrenOf(v: Vantage): Vantage[] {
  return VANTAGES.filter((node) => PARENT[node] === v);
}

export interface GateProfile {
  readonly id: string;
  readonly name: string;
}

export interface GateTree {
  readonly tag: string;
  readonly word: string;
  readonly nodes: Readonly<Record<Vantage, string>>;
  readonly types: { readonly reseller: string; readonly customer: string; readonly department: string };
  readonly gateCol: Collection;
  readonly workCol: Collection;
  /** The live map (R11): object id → the node it sits at now, by kind ("gateCol", "run", …). */
  readonly placed: Map<string, Map<string, Vantage>>;
  /** `gateCol`'s first record at each node. */
  readonly records: Readonly<Record<Vantage, string>>;
  readonly people: Readonly<Record<'pA' | 'pA2' | 'pDept' | 'pB' | 'pDual', Person>>;
  /** Assignment ids: `pA@A`, `pA2@A2`, `pDept@A2-dept`, `pB@B`, `pDual@A1`, `pDual@B1`, `nodeAdminA@A`. */
  readonly assignments: Map<string, string>;
  /** The seven vantages' clients; the root is ADMIN_TOKEN. */
  readonly clients: Record<Vantage, Client>;
  readonly nodeAdmin: NodeAdmin | null;
  /** Profiles and grants this tree made, removed in `tearDownGate`. */
  readonly made: { profiles: string[]; grants: string[]; objectGrants: string[] };
}

export interface NodeAdmin {
  readonly person: Person;
  readonly profile: GateProfile;
  readonly reader: GateProfile;
  readonly assignment: string;
  readonly client: Client;
}

export interface GateOptions {
  /** Build `nodeAdminA` and its profiles (R12). */
  readonly nodeAdmin?: boolean;
  /** Extra system permissions for `nodeAdminA`'s profile (a module route's permission, say). */
  readonly nodeAdminExtra?: readonly string[];
  /** Records of `gateCol`, one per node (default true). */
  readonly records?: boolean;
}

/**
 * `nodeAdminA`'s system permissions (R12): `CUSTOMIZE_APPLICATION` is `ui.brand.name`'s write
 * permission, and `VIEW_SETUP` admits any settings write (p2/06 R9) before 07 R29 judges the key.
 */
export const NODE_ADMIN_PERMISSIONS = ['API_ACCESS', 'MANAGE_USERS', 'MANAGE_ORG_TREE', 'VIEW_NODE_USAGE', 'VIEW_SETUP', 'CUSTOMIZE_APPLICATION'] as const;

/** The `nodeAdminEditable` key `nodeAdminA` writes (07 R28). */
export const MARKED_KEY = 'ui.brand.name';
/** An `org-node` key that is not `nodeAdminEditable` (07 R28, §5 Q5). */
export const UNMARKED_KEY = 'notify.from.name';

function show(value: unknown): string {
  return JSON.stringify(value);
}

async function eventually(what: string, check: () => Promise<boolean>, ms = 30_000): Promise<void> {
  const deadline = Date.now() + ms;
  while (Date.now() < deadline) {
    if (await check()) return;
    await sleep(250);
  }
  throw new Error(`${what}: not within ${ms} ms`);
}

/** Records `id` of `kind` at `node` in the live map. */
export function place(tree: GateTree, kind: string, id: string, node: Vantage): void {
  let byKind = tree.placed.get(kind);
  if (byKind === undefined) {
    byKind = new Map();
    tree.placed.set(kind, byKind);
  }
  byKind.set(id, node);
}

/** The ids of `kind` the live map has at the nodes of v's reach, sorted. */
export function expectedFor(tree: GateTree, kind: string, v: Vantage): string[] {
  const reach = reachOf(v);
  return [...(tree.placed.get(kind) ?? new Map<string, Vantage>()).entries()]
    .filter(([, node]) => reach.includes(node))
    .map(([id]) => id)
    .sort();
}

/** The ids of `kind` the live map has outside v's reach, sorted. */
export function outsideOf(tree: GateTree, kind: string, v: Vantage): string[] {
  const reach = reachOf(v);
  return [...(tree.placed.get(kind) ?? new Map<string, Vantage>()).entries()]
    .filter(([, node]) => !reach.includes(node))
    .map(([id]) => id)
    .sort();
}

/** Every id of `kind` the live map holds, sorted. */
export function allOf(tree: GateTree, kind: string): string[] {
  return [...(tree.placed.get(kind) ?? new Map<string, Vantage>()).keys()].sort();
}

/** The vantage whose node id is `id`, or null. */
export function vantageOf(tree: GateTree, id: string): Vantage | null {
  return VANTAGES.find((v) => tree.nodes[v] === id) ?? null;
}

/** Signs `person` in bound at `assignmentId` through the gate token client; checks the binding. */
export async function bindAt(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  person: Person,
  assignmentId: string,
  label: string,
  client: OidcClient = oidcClient as OidcClient,
): Promise<Client> {
  const browser = await Browser.open(playwright);
  try {
    const { stop, flow } = await signIn(browser, client, person, { prompt: 'select_account' });
    const done = pickerOf(stop.page) === null ? stop : await choose(browser, stop.page, client, assignmentId);
    const token = (await redeem(request, done, flow)).accessToken;
    expect(claimsOf(token).org_assignment, `${label} is bound where the case expects`).toBe(claimId(assignmentId));
    return asBearer(token, label);
  } finally {
    await browser.dispose();
  }
}

async function createProfile(request: APIRequestContext, name: string, attributes: Record<string, unknown> = {}): Promise<string> {
  const body = { data: { type: 'profiles', attributes: { name, description: 'kn-acceptance p9/14 gate', ...attributes } } };
  const deadline = Date.now() + 15_000;
  let created = await call(request, admin, 'POST', '/api/profiles', body);
  while (created.status === 503 && Date.now() < deadline) {
    await sleep(250);
    created = await call(request, admin, 'POST', '/api/profiles', body);
  }
  expect(created.status, `profile ${name}: ${show(created.body)}`).toBe(201);
  return resourceOf(created).id;
}

/** Grants a system permission to `profile` as the root; returns the grant's id. */
export async function grantSystem(request: APIRequestContext, profile: string, permission: string): Promise<string> {
  const created = await call(request, admin, 'POST', '/api/profile-system-permissions', {
    data: {
      type: 'profile-system-permissions',
      attributes: { permissionName: permission },
      relationships: { profileId: { data: { type: 'profiles', id: profile } } },
    },
  });
  expect(created.status, `grant ${permission}: ${show(created.body)}`).toBe(201);
  return resourceOf(created).id;
}

/** Grants object permissions on `collection` to `profile`; returns the grant's id. */
export async function grantObject(
  request: APIRequestContext,
  profile: string,
  collection: Collection,
  crud: { canCreate: boolean; canRead: boolean; canEdit: boolean; canDelete: boolean },
): Promise<string> {
  const created = await call(request, admin, 'POST', '/api/profile-object-permissions', {
    data: {
      type: 'profile-object-permissions',
      attributes: crud,
      relationships: {
        profileId: { data: { type: 'profiles', id: profile } },
        collectionId: { data: { type: 'collections', id: collection.id } },
      },
    },
  });
  expect(created.status, `object grant on ${collection.name}: ${show(created.body)}`).toBe(201);
  return resourceOf(created).id;
}

async function createWorkCollection(request: APIRequestContext, tag: string): Promise<Collection> {
  const name = `acc_p914_${tag}_w_${RUN}`.replace(/-/g, '_');
  const created = await withCollectionPrefix(name, (idPrefix) => call(request, admin, 'POST', '/api/collections', { data: { type: 'collections', attributes: { name, displayName: `Acc ${name}`, idPrefix } } }));
  expect(created.status, `create collection ${name}: ${show(created.body)}`).toBe(201);
  const id = resourceOf(created).id;
  const field = await call(request, admin, 'POST', '/api/fields', {
    data: {
      type: 'fields',
      attributes: { name: 'name', displayName: 'Name', fieldType: 'STRING' },
      relationships: { collectionId: { data: { type: 'collections', id } } },
    },
  });
  expect(field.status, show(field.body)).toBe(201);
  await eventually(`record route /api/${name}`, async () => (await call(request, admin, 'GET', `/api/${name}?page[size]=1`)).status === 200);
  return { id, name };
}

/** Creates a `gateCol` record at `node` as the root; places it in the live map; returns its id. */
export async function gateRecordAt(request: APIRequestContext, tree: GateTree, name: string, node: Vantage): Promise<string> {
  const result = await call(request, admin, 'POST', `/api/${tree.gateCol.name}`, {
    data: { type: tree.gateCol.name, attributes: { name, happenedAt: new Date().toISOString() }, relationships: toNode(tree.nodes[node]) },
  });
  expect(result.status, `create ${name} at ${node}: ${show(result.body)}`).toBe(201);
  const id = resourceOf(result).id;
  place(tree, 'gateCol', id, node);
  return id;
}

/**
 * Builds the gate tree under tenant A's root as the root (R11, R12). `tag` keeps one file's names
 * apart from another's.
 */
export async function buildGateTree(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  tag: string,
  options: GateOptions = {},
): Promise<GateTree> {
  const types = { reseller: `gate-reseller-${tag}-${RUN}`, customer: `gate-customer-${tag}-${RUN}`, department: `gate-department-${tag}-${RUN}` };
  await createType(request, admin, types.reseller, [ROOT_TYPE]);
  await createType(request, admin, types.customer, [types.reseller]);
  await createType(request, admin, types.department, [types.customer]);
  const root = await ownRootNodeId(request, admin);
  const a = await createNode(request, admin, `Gate A ${tag} ${RUN}`, types.reseller, root);
  const a1 = await createNode(request, admin, `Gate A1 ${tag} ${RUN}`, types.customer, a);
  const a2 = await createNode(request, admin, `Gate A2 ${tag} ${RUN}`, types.customer, a);
  const a2dept = await createNode(request, admin, `Gate A2-dept ${tag} ${RUN}`, types.department, a2);
  const b = await createNode(request, admin, `Gate B ${tag} ${RUN}`, types.reseller, root);
  const b1 = await createNode(request, admin, `Gate B1 ${tag} ${RUN}`, types.customer, b);
  const nodes: Record<Vantage, string> = { root, A: a, A1: a1, A2: a2, 'A2-dept': a2dept, B: b, B1: b1 };

  const word = `zg${tag}${RUN}`.replace(/[^a-z0-9]/gi, '').toLowerCase();
  const gateCol = await createTrackedCollection(request, `g14_${tag}_g`, {});
  const ref = await call(request, admin, 'POST', '/api/fields', {
    data: {
      type: 'fields',
      attributes: { name: 'ref', displayName: 'ref', fieldType: 'LOOKUP' },
      relationships: { collectionId: { data: { type: 'collections', id: gateCol.id } }, referenceCollectionId: { data: { type: 'collections', id: gateCol.id } } },
    },
  });
  expect(ref.status, show(ref.body)).toBe(201);
  await addStageField(request, gateCol);
  const workCol = await createWorkCollection(request, tag);

  const made = { profiles: [] as string[], grants: [] as string[], objectGrants: [] as string[] };
  const tree: GateTree = {
    tag,
    word,
    nodes,
    types,
    gateCol,
    workCol,
    placed: new Map(),
    records: {} as Record<Vantage, string>,
    people: {} as GateTree['people'],
    assignments: new Map(),
    clients: { root: { ...admin, label: 'root' } } as Record<Vantage, Client>,
    nodeAdmin: null,
    made,
  };

  if (options.records !== false) {
    const records = {} as Record<Vantage, string>;
    for (const v of VANTAGES) {
      records[v] = await gateRecordAt(request, tree, `${word} ${v}`, v);
    }
    (tree as { records: Record<Vantage, string> }).records = records;
  }

  const sysAdmin = await profileIdOf(request, SYSTEM_ADMINISTRATOR);
  const pA = await newPerson(playwright, request, null);
  const pA2 = await newPerson(playwright, request, null);
  const pDept = await newPerson(playwright, request, null);
  const pB = await newPerson(playwright, request, null);
  const pDual = await newPerson(playwright, request, null);
  (tree as { people: GateTree['people'] }).people = { pA, pA2, pDept, pB, pDual };
  const assigned: Array<[string, Person, Vantage, Vantage]> = [
    ['pA@A', pA, 'A', 'A'],
    ['pA2@A2', pA2, 'A2', 'A2'],
    ['pDept@A2-dept', pDept, 'A2-dept', 'A2-dept'],
    ['pB@B', pB, 'B', 'B'],
    ['pDual@A1', pDual, 'A1', 'A1'],
    ['pDual@B1', pDual, 'B1', 'B1'],
  ];
  for (const [key, person, node] of assigned) {
    tree.assignments.set(key, await assign(request, person.id, nodes[node], sysAdmin));
  }
  for (const [key, person, node, vantage] of assigned) {
    tree.clients[vantage] = await bindAt(playwright, request, person, tree.assignments.get(key) as string, `vantage ${vantage}`);
    void node;
  }

  if (options.nodeAdmin === true) {
    const readerName = `Acc p914 reader ${tag} ${RUN}`;
    const reader = await createProfile(request, readerName);
    made.profiles.push(reader);
    made.grants.push(await grantSystem(request, reader, 'API_ACCESS'));
    made.objectGrants.push(await grantObject(request, reader, gateCol, { canCreate: false, canRead: true, canEdit: false, canDelete: false }));
    const adminName = `Acc p914 node admin ${tag} ${RUN}`;
    const profile = await createProfile(request, adminName, { assignableProfiles: [readerName] });
    made.profiles.unshift(profile);
    for (const permission of [...NODE_ADMIN_PERMISSIONS, ...(options.nodeAdminExtra ?? [])]) {
      made.grants.push(await grantSystem(request, profile, permission));
    }
    for (const collection of [gateCol, workCol]) {
      made.objectGrants.push(await grantObject(request, profile, collection, { canCreate: true, canRead: true, canEdit: true, canDelete: true }));
    }
    const person = await newPerson(playwright, request, null);
    const assignment = await assign(request, person.id, nodes.A, profile);
    tree.assignments.set('nodeAdminA@A', assignment);
    const client = await bindAt(playwright, request, person, assignment, 'nodeAdminA at A');
    (tree as { nodeAdmin: NodeAdmin | null }).nodeAdmin = {
      person,
      profile: { id: profile, name: adminName },
      reader: { id: reader, name: readerName },
      assignment,
      client,
    };
  }
  return tree;
}

/** Every user the tree made. */
export function usersOf(tree: GateTree): string[] {
  const people = Object.values(tree.people).map((person) => person.id);
  return tree.nodeAdmin === null ? people : [...people, tree.nodeAdmin.person.id];
}

/**
 * Removes the tree (R11): the people retired and their assignments deleted, the records and
 * collections, the profiles and grants, then the nodes leaves first and the types. `extraNodes`
 * are nodes a case added (deleted first).
 */
export async function tearDownGate(request: APIRequestContext, tree: GateTree | undefined, extraNodes: readonly string[] = []): Promise<void> {
  if (tree === undefined) return;
  await retire(request, usersOf(tree));
  for (const collection of [tree.gateCol, tree.workCol]) {
    await deleteCollection(request, collection);
  }
  for (const grant of tree.made.objectGrants) {
    await call(request, admin, 'DELETE', `/api/profile-object-permissions/${grant}`);
  }
  for (const grant of tree.made.grants) {
    await call(request, admin, 'DELETE', `/api/profile-system-permissions/${grant}`);
  }
  for (const profile of tree.made.profiles) {
    const result = await call(request, admin, 'DELETE', `/api/profiles/${profile}`);
    expect([204, 404], `clean up profile ${profile}: ${show(result.body)}`).toContain(result.status);
  }
  const n = tree.nodes;
  await cleanUp(request, admin, [...extraNodes, n['A2-dept'], n.A1, n.A2, n.B1, n.A, n.B], []);
  await cleanUp(request, admin, [], [tree.types.department, tree.types.customer, tree.types.reseller]);
}

// ---------------------------------------------------------------------------------------------
// Reads
// ---------------------------------------------------------------------------------------------

/** The ids a client lists at `path` (one page of 200); asserts 200. */
export async function listIds(request: APIRequestContext, client: Client, path: string): Promise<string[]> {
  const separator = path.includes('?') ? '&' : '?';
  const result = await call(request, client, 'GET', `${path}${separator}page[size]=200`);
  expect(result.status, `${client.label} lists ${path}: ${show(result.body)}`).toBe(200);
  return resourcesOf(result).map((row) => row.id).sort();
}

/** The `gateCol` ids `client` lists, restricted to the tree's own records. */
export async function gateIdsSeen(request: APIRequestContext, tree: GateTree, client: Client, query = ''): Promise<string[]> {
  const known = new Set(allOf(tree, 'gateCol'));
  return (await listIds(request, client, `/api/${tree.gateCol.name}${query === '' ? '' : `?${query.replace(/^[?&]/, '')}`}`)).filter((id) => known.has(id));
}

/** A relationship's id on a resource-shaped value. */
export function relatedOf(value: unknown, name: string): string | null {
  if (!isRecord(value) || !isRecord(value.relationships)) return null;
  const rel = value.relationships[name];
  return isRecord(rel) && isRecord(rel.data) && typeof rel.data.id === 'string' ? rel.data.id : null;
}

/** Moves `gateCol` record `id` to `node` as the root and updates the live map. */
export async function moveGateRecord(request: APIRequestContext, tree: GateTree, id: string, node: Vantage): Promise<void> {
  const result = await call(request, admin, 'PATCH', `/api/${tree.gateCol.name}/${id}`, {
    data: { type: tree.gateCol.name, id, attributes: {}, relationships: toNode(tree.nodes[node]) },
  });
  expect(result.status, `move ${id} to ${node}: ${show(result.body)}`).toBe(200);
  place(tree, 'gateCol', id, node);
}
