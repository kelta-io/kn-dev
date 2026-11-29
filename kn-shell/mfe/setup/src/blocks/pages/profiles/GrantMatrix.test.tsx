import { screen, waitFor, within } from '@testing-library/react';
import type { ReactNode } from 'react';
import { describe, expect, it } from 'vitest';
import { type ApiHandler, apiError, jsonApi, list } from '../../../../../../src/testing/shell.tsx';
import { renderScreen } from '../../../testing.tsx';
import { SetupTabs } from '../../routes/SetupTabs.tsx';
import { ProfileHeader } from './actions.tsx';
import { GrantMatrix } from './GrantMatrix.tsx';

const NODE = { testId: 'view-node-n', nodeId: 'n', slotIds: {}, dispatch: () => undefined, on: {}, pending: false };

/** The seeded profile detail: the header, then a tab per grant scope, the route's `id` bound. */
function SeededDetail({ id }: { readonly id: string }): ReactNode {
  const matrix = (scope: string) => <GrantMatrix {...NODE} slots={{}} props={{ profile: id, scope }} />;
  return (
    <>
      <ProfileHeader {...NODE} slots={{}} props={{ profile: id }} />
      <SetupTabs
        {...NODE}
        props={{
          label: 'Permissions',
          tabs: [
            { label: 'System permissions', value: 'system' },
            { label: 'Object permissions', value: 'object' },
            { label: 'Field permissions', value: 'field' },
          ],
        }}
        slots={{ tab1: matrix('system'), tab2: matrix('object'), tab3: matrix('field') }}
      />
    </>
  );
}
const renderShell = (path: string, options: Parameters<typeof renderScreen>[2] = {}) =>
  renderScreen(path, (props) => <SeededDetail id={String(props.id)} />, options);

const ID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a';
const COPY = '0190a8f2-7b3c-7d4e-8f5a-000000000002';
const COLLECTION = '0190a8f2-7b3c-7d4e-8f5a-00000000c011';
const FIELD = '0190a8f2-7b3c-7d4e-8f5a-00000000f001';

const profile = (isSystem: boolean, name = 'Sales') =>
  jsonApi(200, { data: { type: 'profiles', id: ID, attributes: { name, description: 'Sellers', isSystem } } });

const CATALOG = () =>
  list([
    {
      type: 'permissions',
      id: 'p1',
      attributes: { name: 'API_ACCESS', displayName: 'API Access', category: 'Data & Reporting', sortOrder: 1 },
    },
    {
      type: 'permissions',
      id: 'p2',
      attributes: {
        name: 'VIEW_ALL_DATA',
        displayName: 'View All Data',
        description: 'Read every record',
        category: 'Data & Reporting',
        sortOrder: 2,
        dataActions: ['read'],
      },
    },
    {
      type: 'permissions',
      id: 'p3',
      attributes: { name: 'MANAGE_TENANTS', displayName: 'Manage Tenants', category: 'Platform', platformOnly: true },
    },
  ]);

const grant = (type: string, id: string, attributes: Record<string, unknown>, refs: Record<string, string> = {}) => ({
  type,
  id,
  attributes,
  relationships: {
    profileId: { data: { type: 'profiles', id: ID } },
    ...Object.fromEntries(Object.entries(refs).map(([k, v]) => [k, { data: { type: 'x', id: v } }])),
  },
});

function api(isSystem: boolean, overrides: Record<string, ApiHandler> = {}): Record<string, ApiHandler> {
  return {
    [`GET /api/profiles/${ID}`]: () => profile(isSystem),
    'GET /api/permissions': CATALOG,
    'GET /api/profile-system-permissions': () =>
      list([grant('profile-system-permissions', 'g1', { permissionName: 'API_ACCESS' })]),
    'GET /api/profile-object-permissions': () => list([]),
    'GET /api/profile-field-permissions': () => list([]),
    'GET /api/collections': () =>
      list([
        {
          type: 'collections',
          id: COLLECTION,
          attributes: { name: 'orders', displayName: 'Orders', active: true, systemCollection: false },
        },
        { type: 'collections', id: 'sys', attributes: { name: 'users', displayName: 'Users', systemCollection: true } },
      ]),
    'GET /api/fields': () =>
      list([{ type: 'fields', id: FIELD, attributes: { name: 'secret', displayName: 'Secret', type: 'STRING' } }]),
    ...overrides,
  };
}

const writes = (requests: readonly { method: string; path: string; body: unknown }[]) =>
  requests.filter((r) => r.method !== 'GET').map((r) => [r.method, r.path, r.body]);

describe('profile editor', () => {
  it('grants a system permission from the catalog, grouped by category', async () => {
    const view = renderShell(`/profiles/${ID}`, {
      api: api(false, {
        'POST /api/profile-system-permissions': () =>
          jsonApi(201, { data: grant('profile-system-permissions', 'g2', {}) }),
      }),
    });
    expect(await screen.findByRole('heading', { level: 1, name: 'Sales' })).toBeVisible();
    expect(await screen.findByRole('heading', { name: 'Data & Reporting' })).toBeVisible();
    expect(screen.queryByRole('checkbox', { name: 'Manage Tenants' })).toBeNull();
    expect(screen.getByRole('checkbox', { name: 'API Access' })).toBeChecked();
    expect(screen.getByRole('checkbox', { name: 'View All Data' })).toHaveAccessibleDescription('Read every record');
    await view.user.click(screen.getByRole('checkbox', { name: 'View All Data' }));
    await view.user.click(within(screen.getByRole('tabpanel')).getByRole('button', { name: 'Save' }));
    await waitFor(() =>
      expect(writes(view.requests)).toEqual([
        [
          'POST',
          '/api/profile-system-permissions',
          {
            data: {
              type: 'profile-system-permissions',
              attributes: { permissionName: 'VIEW_ALL_DATA' },
              relationships: { profileId: { data: { type: 'profiles', id: ID } } },
            },
          },
        ],
      ]),
    );
    expect(screen.getByRole('button', { name: 'Edit' })).toBeVisible();
    expect(screen.getByRole('button', { name: 'Delete' })).toBeVisible();
  });

  it('a built-in profile shows its badge, no Edit or Delete, and fixed system permissions', async () => {
    renderShell(`/profiles/${ID}`, { api: api(true) });
    expect(await screen.findByText('Built in', { exact: true })).toBeVisible();
    expect(await screen.findByRole('checkbox', { name: 'API Access' })).toBeDisabled();
    expect(screen.queryByRole('button', { name: 'Edit' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Delete' })).toBeNull();
    expect(screen.getByRole('button', { name: 'Copy' })).toBeVisible();
  });

  it('sets object permissions, data collections first, system ones behind a toggle', async () => {
    const view = renderShell(`/profiles/${ID}`, {
      api: api(true, {
        'GET /api/profile-system-permissions': () =>
          list([grant('profile-system-permissions', 'g1', { permissionName: 'VIEW_ALL_DATA' })]),
        'POST /api/profile-object-permissions': () =>
          jsonApi(201, { data: grant('profile-object-permissions', 'o1', {}) }),
      }),
    });
    await screen.findByRole('heading', { level: 1, name: 'Sales' });
    await view.user.click(screen.getByRole('tab', { name: 'Object permissions' }));
    const read = await screen.findByRole('checkbox', { name: 'Orders: Read' });
    expect(screen.queryByRole('checkbox', { name: 'Users: Read' })).toBeNull();
    expect(screen.getByText('from View All Data')).toBeVisible();
    await view.user.click(read);
    await view.user.click(screen.getByRole('checkbox', { name: 'Orders: Create' }));
    await view.user.click(within(screen.getByRole('tabpanel')).getByRole('button', { name: 'Save' }));
    await waitFor(() => expect(writes(view.requests)).toHaveLength(1));
    expect(writes(view.requests)[0]).toEqual([
      'POST',
      '/api/profile-object-permissions',
      {
        data: {
          type: 'profile-object-permissions',
          attributes: { canRead: true, canCreate: true, canEdit: false, canDelete: false },
          relationships: {
            profileId: { data: { type: 'profiles', id: ID } },
            collectionId: { data: { type: 'collections', id: COLLECTION } },
          },
        },
      },
    ]);
    await view.user.click(screen.getByRole('switch', { name: 'Show system collections' }));
    expect(screen.getByRole('checkbox', { name: 'Users: Read' })).toBeVisible();
  });

  it('clearing every flag of a grant deletes it', async () => {
    const view = renderShell(`/profiles/${ID}`, {
      api: api(false, {
        'GET /api/profile-object-permissions': () =>
          list([grant('profile-object-permissions', 'o1', { canRead: true }, { collectionId: COLLECTION })]),
        'DELETE /api/profile-object-permissions/o1': () => jsonApi(204),
      }),
    });
    await screen.findByRole('heading', { level: 1, name: 'Sales' });
    await view.user.click(screen.getByRole('tab', { name: 'Object permissions' }));
    const read = await screen.findByRole('checkbox', { name: 'Orders: Read' });
    expect(read).toBeChecked();
    await view.user.click(read);
    await view.user.click(within(screen.getByRole('tabpanel')).getByRole('button', { name: 'Save' }));
    await waitFor(() =>
      expect(writes(view.requests)).toEqual([['DELETE', '/api/profile-object-permissions/o1', undefined]]),
    );
  });

  it('hides a field, and shows the first failed write with its pointer', async () => {
    const view = renderShell(`/profiles/${ID}`, {
      api: api(false, {
        'POST /api/profile-field-permissions': () =>
          apiError(400, 'enum', 'Value must be one of the allowed values', '/data/attributes/visibility'),
      }),
    });
    await screen.findByRole('heading', { level: 1, name: 'Sales' });
    await view.user.click(screen.getByRole('tab', { name: 'Field permissions' }));
    await view.user.selectOptions(await screen.findByLabelText('Collection'), 'Orders');
    await view.user.selectOptions(await screen.findByLabelText('Secret visibility'), 'Hidden');
    await view.user.click(within(screen.getByRole('tabpanel')).getByRole('button', { name: 'Save' }));
    expect(
      await screen.findByText('Value must be one of the allowed values (/data/attributes/visibility)'),
    ).toBeVisible();
    const [write] = writes(view.requests);
    expect(write?.[2]).toMatchObject({
      data: {
        attributes: { visibility: 'HIDDEN' },
        relationships: { fieldId: { data: { type: 'fields', id: FIELD } } },
      },
    });
  });

  it('copies a profile with its grants and opens the copy', async () => {
    const view = renderShell(`/profiles/${ID}`, {
      api: api(true, {
        'POST /api/profiles': () =>
          jsonApi(201, { data: { type: 'profiles', id: COPY, attributes: { name: 'Mine' } } }),
        'POST /api/profile-system-permissions': () =>
          jsonApi(201, { data: grant('profile-system-permissions', 'n', {}) }),
        [`GET /api/profiles/${COPY}`]: () =>
          jsonApi(200, { data: { type: 'profiles', id: COPY, attributes: { name: 'Mine', isSystem: false } } }),
      }),
    });
    await screen.findByRole('heading', { level: 1, name: 'Sales' });
    await view.user.click(screen.getByRole('button', { name: 'Copy' }));
    const dialog = await screen.findByRole('dialog');
    const name = within(dialog).getByLabelText('Name', { exact: false });
    expect(name).toHaveValue('Copy of Sales');
    await view.user.clear(name);
    await view.user.type(name, 'Mine');
    await view.user.click(within(dialog).getByRole('button', { name: 'Copy' }));
    await waitFor(() => expect(view.router.state.location.pathname).toBe(`/acme-co/profiles/${COPY}`));
    expect(writes(view.requests).map(([method, path]) => [method, path])).toEqual([
      ['POST', '/api/profiles'],
      ['POST', '/api/profile-system-permissions'],
    ]);
    expect(writes(view.requests)[1]?.[2]).toMatchObject({
      data: { attributes: { permissionName: 'API_ACCESS' }, relationships: { profileId: { data: { id: COPY } } } },
    });
  });

  it('a profile its users hold is not deleted, and says why', async () => {
    const view = renderShell(`/profiles/${ID}`, {
      api: api(false, {
        [`DELETE /api/profiles/${ID}`]: () => apiError(409, 'REFERENCED_RECORD', 'still referenced'),
      }),
    });
    await screen.findByRole('heading', { level: 1, name: 'Sales' });
    await view.user.click(screen.getByRole('button', { name: 'Delete' }));
    await view.user.click(await screen.findByTestId('confirm-dialog-confirm'));
    expect(await screen.findByText('Users hold this profile: move them to another profile first.')).toBeVisible();
    expect(view.router.state.location.pathname).toBe(`/acme-co/profiles/${ID}`);
  });

  it('a caller who cannot write grants sees them read-only', async () => {
    renderShell(`/profiles/${ID}`, {
      api: api(false),
      objectPermissions: {
        'profile-system-permissions': { canRead: true, canCreate: false, canEdit: false, canDelete: false },
        profiles: { canRead: true, canCreate: false, canEdit: false, canDelete: false },
      },
    });
    expect(await screen.findByRole('checkbox', { name: 'API Access' })).toBeDisabled();
    expect(screen.queryByRole('button', { name: 'Edit' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Copy' })).toBeNull();
  });
});
