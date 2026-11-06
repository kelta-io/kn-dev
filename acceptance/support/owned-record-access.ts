/** Explicit positive-fixture access through ordinary metadata APIs (P2/04+14).
 * Generic collection creation never calls this without an audited per-job request.
 * Field/relationship names are the public profile-object-permissions metadata contract.
 */
export interface RecordAccess {
  readonly canRead?: boolean;
  readonly canCreate?: boolean;
  readonly canEdit?: boolean;
  readonly canDelete?: boolean;
}
export interface FixtureReply { readonly status: number; readonly body: unknown }
export type FixtureCall = (method: 'GET' | 'POST' | 'DELETE', path: string, body?: Record<string, unknown>) => Promise<FixtureReply>;
export type FixtureSettle = (description: string, check: () => Promise<boolean>) => Promise<void>;
const FLAGS = ['canRead', 'canCreate', 'canEdit', 'canDelete'] as const;
function object(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}
function resource(reply: FixtureReply, type: string, id?: string, status = 200): Record<string, unknown> {
  if (reply.status !== status) throw new Error(`fixture ${type}: HTTP ${reply.status}`);
  const data = object(reply.body) ? reply.body.data : undefined;
  if (!object(data) || data.type !== type || typeof data.id !== 'string' || data.id === '' || (id !== undefined && data.id !== id)) {
    throw new Error(`fixture ${type}: resource binding differs`);
  }
  return data;
}
function related(data: Record<string, unknown>, key: string, type: string): string {
  const relations = data.relationships;
  const relation = object(relations) ? relations[key] : undefined;
  const target = object(relation) ? relation.data : undefined;
  if (!object(target) || target.type !== type || typeof target.id !== 'string' || target.id === '') {
    throw new Error(`fixture ${key}: relationship binding missing or invalid`);
  }
  return target.id;
}
async function fresh(call: FixtureCall, settle: FixtureSettle, path: string): Promise<FixtureReply> {
  let result: FixtureReply = {status: 503, body: null};
  await settle(`fresh metadata ${path}`, async () => {
    result = await call('GET', path);
    return result.status !== 503;
  });
  return result;
}

/**
 * A `503` is the platform saying the attempt rolled back while a replica converges after a
 * metadata change, and to retry. A fixture write waits it out as its reads do.
 */
async function whileBusy(call: FixtureCall, settle: FixtureSettle, method: 'POST' | 'DELETE', path: string, body?: Record<string, unknown>): Promise<FixtureReply> {
  let result: FixtureReply = {status: 503, body: null};
  await settle(`${method} ${path}`, async () => {
    // `settle` may ask again after an answer (a suite's helper wants two in a row, to cover two
    // replicas): a write that was answered is never sent twice.
    if (result.status !== 503) return true;
    result = await call(method, path, body);
    return result.status !== 503;
  });
  return result;
}

/** No reads or writes in P1 or without explicit opt-in. Never guesses a profile/tenant UUID. */
export async function grantOwnedRecordAccess(
  call: FixtureCall,
  settle: FixtureSettle,
  built14: boolean,
  collection: {readonly id: string; readonly name: string},
  access?: RecordAccess,
  beneficiary: FixtureCall = call,
): Promise<string | undefined> {
  if (!built14 || access === undefined) return undefined;
  if (Object.entries(access).some(([key, value]) => !FLAGS.some(flag => flag === key) || typeof value !== 'boolean') ||
      !FLAGS.some(flag => access[flag] === true)) throw new Error('fixture access requires explicit known capability bits');
  const flags = Object.fromEntries(FLAGS.map(flag => [flag, access[flag] === true]));
  const {id: collectionId, name: collectionName} = collection;
  const me = resource(await fresh(beneficiary, settle, '/api/me'), 'principals');
  const profile = related(me, 'profile', 'profiles');
  resource(await fresh(call, settle, `/api/profiles/${encodeURIComponent(profile)}`), 'profiles', profile);
  const owned = resource(await fresh(call, settle, `/api/collections/${encodeURIComponent(collectionId)}`), 'collections', collectionId);
  if (!object(owned.attributes) || owned.attributes.name !== collectionName) throw new Error('fixture collection name binding differs');
  const created = await whileBusy(call, settle, 'POST', '/api/profile-object-permissions', {data: {
    type: 'profile-object-permissions', attributes: flags, relationships: {
      profileId: {data: {type: 'profiles', id: profile}},
      collectionId: {data: {type: 'collections', id: collectionId}},
    },
  }});
  if (created.status !== 201) throw new Error(`fixture object grant create: HTTP ${created.status}`);
  const row = resource(created, 'profile-object-permissions', undefined, 201);
  const id = String(row.id);
  try {
    const persisted = resource(await fresh(call, settle, `/api/profile-object-permissions/${encodeURIComponent(id)}`), 'profile-object-permissions', id);
    for (const value of [row, persisted]) {
      const attributes = value.attributes;
      if (related(value, 'profileId', 'profiles') !== profile || related(value, 'collectionId', 'collections') !== collectionId ||
          !object(attributes) || FLAGS.some(flag => attributes[flag] !== flags[flag])) {
        throw new Error('fixture object grant foreign binding or capability mismatch');
      }
    }
  } catch (failure) {
    try { await releaseOwnedRecordAccess(call, settle, id); }
    catch (cleanup) { throw new AggregateError([failure, cleanup], 'fixture grant verification and cleanup failed'); }
    throw failure;
  }
  return id;
}

/** Delete the exact created grant before its collection; wait only for metadata admission. */
export async function releaseOwnedRecordAccess(call: FixtureCall, settle: FixtureSettle, id: string): Promise<void> {
  resource(await fresh(call, settle, '/api/me'), 'principals');
  const deleted = await whileBusy(call, settle, 'DELETE', `/api/profile-object-permissions/${encodeURIComponent(id)}`);
  if (deleted.status === 404) {
    const absent = await fresh(call, settle, `/api/profile-object-permissions/${encodeURIComponent(id)}`);
    if (absent.status !== 404) throw new Error('fixture grant cleanup absence not confirmed');
  } else if (deleted.status !== 204) throw new Error(`fixture object grant cleanup: HTTP ${deleted.status}`);
  resource(await fresh(call, settle, '/api/me'), 'principals');
}

/** A read-only admission barrier before a subsequent metadata cleanup mutation. */
export async function awaitFixtureMetadata(call: FixtureCall, settle: FixtureSettle): Promise<void> {
  resource(await fresh(call, settle, '/api/me'), 'principals');
}
