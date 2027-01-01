/**
 * Moves a person to a profile of a test's own, and back. The seeded profiles are fixed, so a case
 * that needs a permission none of them holds, or needs someone without one, does it this way. Not a
 * test file.
 */
import type { FixtureReply, FixtureSettle } from './owned-record-access';

type Call = (method: 'GET' | 'POST' | 'PATCH' | 'DELETE', path: string, body?: Record<string, unknown>) => Promise<FixtureReply>;
type Held = { readonly id: string; readonly relationships?: Record<string, { readonly data?: { readonly id?: string } | null }>; readonly attributes: Record<string, unknown> };

const data = (reply: FixtureReply, status: number): Held => {
  if (reply.status !== status) throw new Error(`fixture profile: HTTP ${reply.status} ${JSON.stringify(reply.body)}`);
  return (reply.body as { data: Held }).data;
};
const to = (type: string, id: string): Record<string, unknown> => ({ data: { type, id } });

export interface OwnProfile {
  grant(permission: string): Promise<void>;
  take(permission: string): Promise<void>;
  /** Moves the person back to where they were. */
  back(): Promise<void>;
}

/** `as` is an administrator's call and `person` the person's own; they get `permissions` alone. */
export async function onOwnProfile(as: Call, person: Call, settle: FixtureSettle, permissions: readonly string[]): Promise<OwnProfile> {
  const me = data(await person('GET', '/api/me'), 200);
  const user = data(await as('GET', `/api/users/${me.id}`), 200);
  const before = user.relationships?.profileId?.data?.id;
  if (before === undefined) throw new Error('fixture profile: the person has none');
  const name = `acc_own_${Date.now().toString(36)}`;
  const profile = data(await as('POST', '/api/profiles', { data: { type: 'profiles', attributes: { name } } }), 201).id;
  const grants = new Map<string, string>();
  const holds = (permission: string, expected: boolean): Promise<void> => settle(`${permission} is ${expected}`, async () => {
    const reply = await person('GET', '/api/me/permissions');
    if (reply.status !== 200) return false;
    const held = data(reply, 200).attributes.systemPermissions as Record<string, boolean> | undefined;
    return (held?.[permission] === true) === expected;
  });
  const give = async (permission: string): Promise<void> => {
    const granted = await as('POST', '/api/profile-system-permissions', { data: {
      type: 'profile-system-permissions', attributes: { permissionName: permission }, relationships: { profileId: to('profiles', profile) },
    } });
    grants.set(permission, data(granted, 201).id);
  };
  const move = async (profileId: string): Promise<void> => {
    data(await as('PATCH', `/api/users/${user.id}`, { data: { type: 'users', id: user.id, relationships: { profileId: to('profiles', profileId) } } }), 200);
  };
  for (const permission of permissions) await give(permission);
  await move(profile);
  for (const permission of permissions) await holds(permission, true);
  return {
    grant: async (permission) => {
      await give(permission);
      await holds(permission, true);
    },
    take: async (permission) => {
      const reply = await as('DELETE', `/api/profile-system-permissions/${grants.get(permission)}`);
      if (reply.status !== 204) throw new Error(`fixture profile: HTTP ${reply.status} ${JSON.stringify(reply.body)}`);
      await holds(permission, false);
    },
    back: async () => {
      await move(String(before));
      await settle('the person is back', async () => {
        const reply = await as('GET', `/api/users/${user.id}`);
        return reply.status === 200 && data(reply, 200).relationships?.profileId?.data?.id === before;
      });
      await as('DELETE', `/api/profiles/${profile}`);
    },
  };
}
