/**
 * Slice p9/07's fixture (kn-dev/specs/p9/07-delegated-node-admin.md): p9/03's tree, three profiles
 * of this run and a node admin bound at A. Self-contained: the suite never imports another
 * suite's runtime.
 *
 *   root ─┬─ A (reseller) ─┬─ A1 (customer)
 *         │                └─ A2 (customer)
 *         └─ B (reseller)
 *
 * Profiles (names carry the tag and the run):
 *   `member`     API_ACCESS
 *   `over`       API_ACCESS, MODIFY_ALL_DATA (listed in the admin's ceiling, but exceeds it: R6 (b))
 *   `nodeAdmin`  API_ACCESS, MANAGE_USERS, MANAGE_ORG_TREE, VIEW_SETUP, CUSTOMIZE_APPLICATION;
 *                assignableProfiles [member, over]
 *
 * People (each a user of tenant A):
 *   `admin`    the node admin: one assignment, at A, `nodeAdmin`; signed in bound at A (`atA`)
 *   `owned`    one assignment, at A1, `member`: every assignment below A (R18)
 *   `shared`   a root assignment (Standard User), and `member` at A1 and at B
 *   `peer`     one assignment, at A itself, `member`
 *   `outsider` one assignment, at B, `member`
 */
import { expect, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';

import { admin, call, cleanUp, isRecord, resourceOf, resourcesOf, RUN, shapeTypes, sleep, type ApiResult, type Client, type Resource, type Shape } from './org-tree';
import { assign, createUser, newPerson, retire, type Person } from './sign-in';
import { buildTree, clientFor, type Tree } from './reach';

export const INVITATIONS = 'org-node-invitations';
export const ASSIGNABLE = 'assignable-profiles';

export const NODE_ADMIN_GRANTS = ['API_ACCESS', 'MANAGE_USERS', 'MANAGE_ORG_TREE', 'VIEW_SETUP', 'CUSTOMIZE_APPLICATION'] as const;

export interface Profiles {
  readonly member: { id: string; name: string };
  readonly over: { id: string; name: string };
  readonly nodeAdmin: { id: string; name: string };
}

export interface User {
  readonly id: string;
  readonly email: string;
}

export interface AdminWorld {
  readonly tree: Tree;
  readonly shape: Shape;
  readonly profiles: Profiles;
  readonly admin: Person;
  readonly adminAtA: string;
  /** The node admin, bound at A. */
  readonly atA: Client;
  readonly owned: User;
  readonly ownedAtA1: string;
  readonly shared: User;
  readonly sharedAtA1: string;
  readonly sharedAtB: string;
  readonly peer: User;
  readonly peerAtA: string;
  readonly outsider: User;
  readonly outsiderAtB: string;
}

function show(result: ApiResult): string {
  return JSON.stringify(result.body);
}

/** Creates a profile as the root admin; a `503` (the tenant converging after a grant edit) is retried for 15 s. */
export async function createProfile(request: APIRequestContext, name: string, attributes: Record<string, unknown> = {}): Promise<string> {
  const body = { data: { type: 'profiles', attributes: { name, description: 'kn-acceptance p9/07', ...attributes } } };
  const deadline = Date.now() + 15_000;
  let created = await call(request, admin, 'POST', '/api/profiles', body);
  while (created.status === 503 && Date.now() < deadline) {
    await sleep(250);
    created = await call(request, admin, 'POST', '/api/profiles', body);
  }
  expect(created.status, `profile ${name}: ${show(created)}`).toBe(201);
  return resourceOf(created).id;
}

/** Grants `permission` to `profile` as the root admin; returns the grant's id. */
export async function grantSystem(request: APIRequestContext, profile: string, permission: string): Promise<string> {
  const created = await call(request, admin, 'POST', '/api/profile-system-permissions', {
    data: {
      type: 'profile-system-permissions',
      attributes: { permissionName: permission },
      relationships: { profileId: { data: { type: 'profiles', id: profile } } },
    },
  });
  expect(created.status, `grant ${permission}: ${show(created)}`).toBe(201);
  return resourceOf(created).id;
}

export async function revokeSystem(request: APIRequestContext, grant: string): Promise<void> {
  const result = await call(request, admin, 'DELETE', `/api/profile-system-permissions/${encodeURIComponent(grant)}`);
  expect([204, 404], `revoke grant ${grant}: ${show(result)}`).toContain(result.status);
}

export function setAssignable(request: APIRequestContext, profile: string, names: readonly string[]): Promise<ApiResult> {
  return call(request, admin, 'PATCH', `/api/profiles/${encodeURIComponent(profile)}`, {
    data: { type: 'profiles', id: profile, attributes: { assignableProfiles: names } },
  });
}

async function dropProfile(request: APIRequestContext, id: string): Promise<void> {
  const result = await call(request, admin, 'DELETE', `/api/profiles/${encodeURIComponent(id)}`);
  expect([204, 404], `clean up profile ${id}: ${show(result)}`).toContain(result.status);
}

async function profilesFor(request: APIRequestContext, tag: string): Promise<Profiles> {
  const memberName = `Acc p907 member ${tag} ${RUN}`;
  const overName = `Acc p907 over ${tag} ${RUN}`;
  const adminName = `Acc p907 node admin ${tag} ${RUN}`;
  const member = await createProfile(request, memberName);
  await grantSystem(request, member, 'API_ACCESS');
  const over = await createProfile(request, overName);
  await grantSystem(request, over, 'API_ACCESS');
  await grantSystem(request, over, 'MODIFY_ALL_DATA');
  const nodeAdmin = await createProfile(request, adminName, { assignableProfiles: [memberName, overName] });
  for (const permission of NODE_ADMIN_GRANTS) {
    await grantSystem(request, nodeAdmin, permission);
  }
  return { member: { id: member, name: memberName }, over: { id: over, name: overName }, nodeAdmin: { id: nodeAdmin, name: adminName } };
}

export async function buildAdminWorld(playwright: PlaywrightWorkerArgs['playwright'], request: APIRequestContext, tag: string): Promise<AdminWorld> {
  const tree = await buildTree(request, tag);
  const shape = shapeTypes(tag);
  const profiles = await profilesFor(request, tag);
  const person = await newPerson(playwright, request, null);
  const adminAtA = await assign(request, person.id, tree.a, profiles.nodeAdmin.id);
  const atA = await clientFor(playwright, request, person, adminAtA, 'node admin at A');

  const owned = await createUser(request, null);
  const ownedAtA1 = await assign(request, owned.id, tree.a1, profiles.member.id);
  const shared = await createUser(request, 'Standard User');
  const sharedAtA1 = await assign(request, shared.id, tree.a1, profiles.member.id);
  const sharedAtB = await assign(request, shared.id, tree.b, profiles.member.id);
  const peer = await createUser(request, null);
  const peerAtA = await assign(request, peer.id, tree.a, profiles.member.id);
  const outsider = await createUser(request, null);
  const outsiderAtB = await assign(request, outsider.id, tree.b, profiles.member.id);

  return {
    tree,
    shape,
    profiles,
    admin: person,
    adminAtA,
    atA,
    owned,
    ownedAtA1,
    shared,
    sharedAtA1,
    sharedAtB,
    peer,
    peerAtA,
    outsider,
    outsiderAtB,
  };
}

/** Retires every user of the world and `extraUsers`, then deletes the nodes, types and profiles. */
export async function tearDownAdmin(
  request: APIRequestContext,
  world: AdminWorld | undefined,
  extraUsers: readonly string[] = [],
  extraNodes: readonly string[] = [],
): Promise<void> {
  if (world === undefined) return;
  await retire(request, [world.admin.id, world.owned.id, world.shared.id, world.peer.id, world.outsider.id, ...extraUsers]);
  const { tree } = world;
  await cleanUp(request, admin, [...extraNodes, tree.a1, tree.a2, tree.a, tree.b], tree.types);
  // The admin profile lists the other two (R5: a listed profile is in use), so it goes first.
  await dropProfile(request, world.profiles.nodeAdmin.id);
  await dropProfile(request, world.profiles.over.id);
  await dropProfile(request, world.profiles.member.id);
}

// ---------------------------------------------------------------------------------------------
// Calls
// ---------------------------------------------------------------------------------------------

export function assignmentBody(userId: string, nodeId: string, profileId: string): unknown {
  return {
    data: {
      type: 'org-assignments',
      attributes: {},
      relationships: {
        user: { data: { type: 'users', id: userId } },
        orgNode: { data: { type: 'org-nodes', id: nodeId } },
        profile: { data: { type: 'profiles', id: profileId } },
      },
    },
  };
}

export function postAssignmentAs(request: APIRequestContext, client: Client, userId: string, nodeId: string, profileId: string): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/org-assignments', assignmentBody(userId, nodeId, profileId));
}

export function patchAssignmentAs(
  request: APIRequestContext,
  client: Client,
  id: string,
  attributes: Record<string, unknown>,
  profileId?: string,
): Promise<ApiResult> {
  const data: Record<string, unknown> = { type: 'org-assignments', id, attributes };
  if (profileId !== undefined) data.relationships = { profile: { data: { type: 'profiles', id: profileId } } };
  return call(request, client, 'PATCH', `/api/org-assignments/${encodeURIComponent(id)}`, { data });
}

export function patchUserAs(request: APIRequestContext, client: Client, id: string, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, client, 'PATCH', `/api/users/${encodeURIComponent(id)}`, { data: { type: 'users', id, attributes } });
}

export function inviteBody(email: string, nodeId: string, profileId: string, attributes: Record<string, unknown> = {}): unknown {
  return {
    data: {
      type: INVITATIONS,
      attributes: { email, ...attributes },
      relationships: {
        orgNode: { data: { type: 'org-nodes', id: nodeId } },
        profile: { data: { type: 'profiles', id: profileId } },
      },
    },
  };
}

export function invite(
  request: APIRequestContext,
  client: Client,
  email: string,
  nodeId: string,
  profileId: string,
  attributes: Record<string, unknown> = {},
): Promise<ApiResult> {
  return call(request, client, 'POST', `/api/${INVITATIONS}`, inviteBody(email, nodeId, profileId, attributes));
}

/**
 * The ids a client lists at `path`: one page of 200 on a paged list, the whole list on an unpaged
 * one (`unpaged`, such as a user's tokens, kn-protocol `openapi/core/tokens.yaml`).
 */
export async function idsSeen(request: APIRequestContext, client: Client, path: string, unpaged = false): Promise<string[]> {
  const separator = path.includes('?') ? '&' : '?';
  const result = await call(request, client, 'GET', unpaged ? path : `${path}${separator}page[size]=200`);
  expect(result.status, `${client.label} lists ${path}: ${show(result)}`).toBe(200);
  return resourcesOf(result).map((row) => row.id);
}

/** The user ids with `email`, as the root admin lists them. */
export async function usersWithEmail(request: APIRequestContext, email: string): Promise<Resource[]> {
  const result = await call(request, admin, 'GET', `/api/users?filter[email][eq]=${encodeURIComponent(email)}`);
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result);
}

export function relationshipOf(resource: Resource, name: string): string | null {
  const data = resource.relationships?.[name]?.data;
  return data === undefined || data === null ? null : data.id;
}

/** The members of a document's `data` object: `type`, `id`, the attribute and relationship names. */
export function shapeOf(result: ApiResult): string[] {
  const data = isRecord(result.body.data) ? result.body.data : {};
  const attributes = isRecord(data.attributes) ? Object.keys(data.attributes) : [];
  const relationships = isRecord(data.relationships) ? Object.keys(data.relationships) : [];
  return [...Object.keys(data), ...attributes.map((n) => `attributes.${n}`), ...relationships.map((n) => `relationships.${n}`)].sort();
}

export function uniqueEmail(tag: string): string {
  return `acc-p907-${tag}-${Date.now().toString(36)}${Math.floor(Math.random() * 1296).toString(36)}@example.com`;
}
